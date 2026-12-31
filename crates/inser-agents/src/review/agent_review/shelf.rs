//! Les fiches de relecture sur le disque : `<données locales>/agent-review/<profil>/<id>.json`, et
//! `dismissed.json`, les empreintes écartées par PR. Lisibles de ce seul compte. `<id>.guard` est tenu
//! par l'Inser qui conduit ou range cette relecture : tant qu'il l'est, aucun autre n'y touche.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::Path;

use super::*;
use crate::persist::{Guard, Storage};

const DISMISSED: &str = "dismissed.json";
/// Fiches gardées par dépôt, et leur âge au plus.
const KEEP: usize = 20;
const MAX_AGE_MS: i64 = 30 * 24 * 3600 * 1000;
/// Remarques écartées gardées par PR.
const MAX_MARKS: usize = 500;
/// Une fiche plus grande ne se relirait pas : elle ne s'écrit pas non plus.
const MAX_FILE: u64 = 4 * 1024 * 1024;

/// Par PR, ce que [`Checked::dismissal`] garde de chaque remarque écartée ; une empreinte seule dans les fichiers d'avant.
pub(super) type Dismissed = BTreeMap<String, BTreeSet<String>>;

fn private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(dir)
}

/// Remplace `name` d'un bloc : un arrêt laisse l'ancien ou le nouveau, jamais un morceau.
pub(super) fn write(dir: &Path, name: &str, value: &impl Serialize) -> Result<(), String> {
    let text = |e: std::io::Error| e.to_string();
    let mut options = std::fs::OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    private_dir(dir).map_err(text)?;
    let (path, new) = (dir.join(name), dir.join(format!(".{name}.new")));
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(tr("the file would exceed 4 MB", "le fichier dépasserait 4 Mo").into());
    }
    let mut file = options.write(true).create(true).truncate(true).open(&new).map_err(text)?;
    file.write_all(&bytes).and_then(|()| file.sync_all()).map_err(text)?;
    std::fs::rename(&new, &path).map_err(text)
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    (meta.is_file() && meta.len() <= MAX_FILE).then(|| serde_json::from_slice(&std::fs::read(path).ok()?).ok()).flatten()
}

/// Le verrou d'une relecture. Le système le rend si le processus meurt : libre, plus personne ne la conduit.
pub(super) struct Held {
    path: PathBuf,
    _guard: Option<Guard>,
}

impl Drop for Held {
    fn drop(&mut self) {
        // Retiré avant d'être rendu : aucun autre processus n'a encore pu le prendre.
        let _ = std::fs::remove_file(&self.path);
    }
}

/// `Err` : un autre Inser tient cette relecture, ou le verrou ne peut pas être pris. Dans le doute, elle vit.
pub(super) fn hold(dir: &Path, id: &str) -> Result<Held, String> {
    private_dir(dir).map_err(|e| e.to_string())?;
    let guard = Storage::dir(dir).guard(id)?;
    Ok(Held { path: dir.join(format!("{id}.guard")), _guard: guard })
}

pub(super) fn record(dir: &Path, id: &str) -> Option<Review> {
    read(&dir.join(format!("{id}.json")))
}

/// Une relecture en cours que ce processus ne conduit pas, relue sur le disque. `true` : son Inser est
/// parti sans la finir, elle est interrompue et reste à ranger.
pub(super) fn look(dir: &Path, known: Review, now_ms: i64) -> (Review, bool) {
    let held = hold(dir, &known.id);
    // Relue sous le verrou : son Inser a pu la finir juste avant de le rendre.
    let mut review = record(dir, &known.id).unwrap_or(known);
    let left = held.is_ok() && review.stage.active();
    if left {
        review.stage = Stage::Interrupted;
        review.ended_ms = Some(now_ms);
    }
    (review, left)
}

/// Les fiches gardées, la plus récente d'abord, et ce que l'utilisateur a écarté. Une relecture que son
/// Inser n'a pas finie est interrompue, et rendue à part : ses copies et ses sessions restent à
/// ranger. Les fiches trop vieilles ou trop nombreuses partent.
pub(super) fn open(dir: &Path, now_ms: i64) -> (Vec<Review>, Dismissed, Vec<Review>) {
    let mut found: Vec<Review> = std::fs::read_dir(dir).into_iter().flatten().flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json") && e.file_name() != DISMISSED && e.file_name() != RULES)
        .filter_map(|e| read::<Review>(&e.path()).filter(|r| e.file_name().to_str() == Some(&format!("{}.json", r.id))))
        .collect();
    found.sort_by_key(|r| std::cmp::Reverse(r.started_ms));
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let (mut kept, mut old, mut cut) = (Vec::new(), Vec::new(), Vec::new());
    for review in found {
        let active = review.stage.active();
        let count = seen.entry(review.pr.repo_key()).or_default();
        *count += 1;
        if !active && (*count > KEEP || now_ms.saturating_sub(review.started_ms) > MAX_AGE_MS) {
            old.push(review);
            continue;
        }
        let (review, left) = if active { look(dir, review, now_ms) } else { (review, false) };
        if left {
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
    read::<super::auto::Rules>(&dir.join(RULES)).unwrap_or_default().by_project()
}

pub(super) fn save_rules(dir: &Path, rules: &super::auto::Rules) -> Result<(), String> {
    write(dir, RULES, rules)
}

pub(super) fn save(dir: &Path, review: &Review) -> Result<(), String> {
    write(dir, &format!("{}.json", review.id), review)
        .map_err(|why| tr_format!("This review could not be saved: {why}", "Cette relecture n'a pas pu être enregistrée : {why}"))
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
