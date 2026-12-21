//! Le Kernel 0.6.1 conserve l'aperçu d'une carte `fs.write` même si le fichier a changé.
//! Son accord ne prend pas de version attendue. Conserver les métadonnées à réception et
//! les comparer juste avant la réponse, sans charger le contenu du fichier protégé.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};
use tokio::runtime::Handle;

use super::{Daemon, lock};
use crate::i18n::tr;

pub(super) struct Pending {
    task: String,
    path: PathBuf,
    received: SystemTime,
    initial: OnceLock<Option<(PathBuf, Stamp)>>,
}

#[derive(Debug, PartialEq, Eq)]
enum Stamp {
    Missing {
        parent_modified: SystemTime,
    },
    File {
        len: u64,
        modified: SystemTime,
        changed: SystemTime,
        #[cfg(unix)]
        identity: (u64, u64),
    },
}

// Une copie restaurée peut garder une ancienne date de modification. Sur Unix, le
// changement d'inode ou de métadonnées laisse une trace distincte dans ctime.
#[cfg(unix)]
fn changed(meta: &fs::Metadata) -> Option<SystemTime> {
    use std::os::unix::fs::MetadataExt;
    let seconds = u64::try_from(meta.ctime()).ok()?;
    let nanos = u32::try_from(meta.ctime_nsec()).ok()?;
    SystemTime::UNIX_EPOCH.checked_add(Duration::new(seconds, nanos))
}

#[cfg(not(unix))]
fn changed(meta: &fs::Metadata) -> Option<SystemTime> {
    meta.created().or_else(|_| meta.modified()).ok()
}

/// La cible est relative au dossier du tour, qui peut être un worktree. N'inspecter
/// ni les chemins sortants, ni les liens, ni les périphériques.
fn stamp(root: &Path, path: &Path) -> Option<Stamp> {
    if !root.is_absolute() || path.file_name().is_none() {
        return None;
    }
    let path = if path.is_absolute() { path.strip_prefix(root).ok()? } else { path };
    if path.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
        return None;
    }
    let mut current = root.to_path_buf();
    let mut parts = path.components().peekable();
    while let Some(part) = parts.next() {
        match part {
            Component::CurDir => continue,
            Component::Normal(name) => current.push(name),
            _ => return None,
        }
        let meta = match fs::symlink_metadata(&current) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let parent = fs::metadata(current.parent()?).ok()?;
                let parent_modified = parent.modified().ok()?.max(changed(&parent)?);
                return Some(Stamp::Missing { parent_modified });
            }
            Err(_) => return None,
        };
        if parts.peek().is_some() {
            if !meta.is_dir() {
                return None;
            }
        } else if meta.is_file() {
            return Some(Stamp::File {
                len: meta.len(),
                modified: meta.modified().ok()?,
                changed: changed(&meta)?,
                #[cfg(unix)]
                identity: {
                    use std::os::unix::fs::MetadataExt;
                    (meta.dev(), meta.ino())
                },
            });
        }
    }
    None
}

/// Au-delà de 4 Kio le journal ne donne que le début du JSON. Ne retenir que les
/// champs complets de premier niveau, jamais un chemin dans une consigne ou un objet imbriqué.
fn created_folder(payload: &Value) -> Option<PathBuf> {
    let mut fields = payload.as_object()?.clone();
    if let Some(cut) = fields.remove("truncated") {
        if !fields.is_empty() {
            return None;
        }
        let mut rest = cut.as_str()?.trim_start().strip_prefix('{')?.trim_start();
        while !rest.is_empty() && rest != "}" {
            let mut keys = serde_json::Deserializer::from_str(rest).into_iter::<String>();
            let key = match keys.next()? {
                Ok(key) => key,
                Err(e) if e.is_eof() => break,
                Err(_) => return None,
            };
            rest = rest[keys.byte_offset()..].trim_start();
            if rest.is_empty() {
                break;
            }
            rest = rest.strip_prefix(':')?.trim_start();
            let mut values = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
            let value = match values.next() {
                Some(Ok(value)) => value,
                None if key != "worktree" => break,
                Some(Err(e)) if e.is_eof() && key != "worktree" => break,
                _ => return None,
            };
            if fields.insert(key, value).is_some() {
                return None;
            }
            rest = rest[values.byte_offset()..].trim_start();
            if rest.is_empty() || rest == "}" {
                break;
            }
            rest = rest.strip_prefix(',')?.trim_start();
        }
    }
    let folder = match fields.get("worktree") {
        Some(Value::String(path)) if !path.is_empty() => path,
        None | Some(Value::Null | Value::String(_)) if fields.get("inPlace")?.as_bool()? => fields.get("repo")?.as_str()?,
        _ => return None,
    };
    let root = PathBuf::from(folder);
    root.is_absolute().then_some(root)
}

impl Pending {
    fn record(&self, daemon: &Daemon) -> Option<&(PathBuf, Stamp)> {
        self.initial
            .get_or_init(|| {
                let params = json!({"taskId": self.task, "limit": 1, "kind": "task.created"});
                let events = daemon.ask("harness_journal", params, Duration::from_secs(8)).ok()?.ok()?;
                let created = events.as_array()?.first()?;
                if created.get("taskId")?.as_str()? != self.task || created.get("kind")?.as_str()? != "task.created" {
                    return None;
                }
                let root = created_folder(created.get("payload")?)?;
                let before = stamp(&root, &self.path)?;
                Some((root, before))
            })
            .as_ref()
    }

    fn unchanged(&self, root: &Path, before: &Stamp) -> bool {
        // Une suppression pendant la lecture de task.created laisse le fichier absent
        // mais modifie son dossier. Une fois son absence établie, les voisins peuvent changer.
        match before {
            Stamp::Missing { parent_modified } => {
                *parent_modified <= self.received && matches!(stamp(root, &self.path), Some(Stamp::Missing { .. }))
            }
            Stamp::File { modified, changed, .. } => {
                (*modified).max(*changed) <= self.received && stamp(root, &self.path).as_ref() == Some(before)
            }
        }
    }
}

impl Daemon {
    pub(in crate::harness) fn observe_write(self: &Arc<Self>, event: &Value, runtime: &Handle) {
        match event.get("type").and_then(Value::as_str) {
            Some("card") => self.watch_write(&event["card"], runtime),
            Some("cardClosed") => {
                if let Some(id) = event.get("cardId").and_then(Value::as_str) {
                    lock(&self.writes).remove(id);
                }
            }
            _ => {}
        }
    }

    pub(in crate::harness) fn watch_write(self: &Arc<Self>, card: &Value, runtime: &Handle) {
        if card.get("name").and_then(Value::as_str) != Some("fs.write") {
            return;
        }
        let Some(id) = card.get("id").and_then(Value::as_str) else { return };
        let mut writes = lock(&self.writes);
        if writes.contains_key(id) {
            return;
        }
        let pending = Arc::new(Pending {
            task: card["taskId"].as_str().unwrap_or_default().into(),
            path: card["input"]["path"].as_str().unwrap_or_default().into(),
            received: SystemTime::now(),
            initial: OnceLock::new(),
        });
        writes.insert(id.to_owned(), pending.clone());
        drop(writes);
        // Le lecteur du daemon doit rester libre pour livrer les réponses au journal.
        let daemon = Arc::downgrade(self);
        runtime.spawn_blocking(move || {
            if let Some(daemon) = daemon.upgrade() {
                pending.record(&daemon);
            }
        });
    }

    pub(super) fn check_write(&self, answer: &Value) -> Result<(), String> {
        if answer.get("decision").and_then(Value::as_str) != Some("allow") {
            return Ok(());
        }
        let Some(id) = answer.get("cardId").and_then(Value::as_str) else { return Ok(()) };
        let pending = lock(&self.writes).get(id).cloned();
        let Some(pending) = pending else { return Ok(()) };
        let (root, before) = pending.record(self).ok_or_else(|| {
            tr(
                "Cannot verify the file for this write. Deny the request and ask the agent to read the file again.",
                "Impossible de vérifier le fichier visé. Refuse la demande et demande à l’agent de relire le fichier.",
            )
            .to_string()
        })?;
        if !pending.unchanged(root, before) {
            return Err(tr(
                "The file changed while this request was open. Nothing was approved. Deny the request and ask for a new preview.",
                "Le fichier a changé pendant la demande. Aucune écriture autorisée. Refuse la demande et demande un nouvel aperçu.",
            )
            .into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(path: &str) -> Pending {
        Pending { task: "test".into(), path: path.into(), received: SystemTime::now(), initial: OnceLock::new() }
    }

    #[test]
    fn a_cut_journal_can_only_supply_complete_top_level_fields() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let wt = repo.join("worktree");
        let encoded = json!(wt).to_string();
        let cut = |prefix: &str| created_folder(&json!({"truncated": prefix}));
        let direct = json!({"repo": repo, "inPlace": true});
        assert_eq!(created_folder(&direct).as_deref(), Some(repo));
        let prefix = format!("{},\"system\":\"long", direct.to_string().trim_end_matches('}'));
        assert_eq!(cut(&prefix).as_deref(), Some(repo));
        let header = format!("{{\"repo\":{},\"worktree\":{encoded}", json!(repo));
        assert_eq!(cut(&format!("{header},\"nested\":{{\"worktree\":\"other\"}},\"x\":\"…")), Some(wt));
        assert!(cut(&header[..header.len() - 1]).is_none());
        assert!(cut(&format!("{header},\"worktree\":{encoded},\"x\":\"")).is_none());
        assert!(cut(&format!("{{\"nested\":{{\"worktree\":{encoded}}},\"x\":\"")).is_none());
        assert!(cut(&format!("{{\"repo\":{},\"inPlace\":false,\"x\":\"", json!(repo))).is_none());
        assert!(created_folder(&json!({"worktree":"relative"})).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn replacement_with_preserved_mtime_before_the_journal_answer_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a");
        let earlier = SystemTime::now() - Duration::from_secs(60);
        fs::write(&file, "old").unwrap();
        let mut check = pending("a");
        check.received = earlier + Duration::from_secs(1);
        let replacement = dir.path().join("new");
        fs::write(&replacement, "new").unwrap();
        fs::File::open(&replacement).unwrap().set_modified(earlier).unwrap();
        fs::rename(replacement, &file).unwrap();
        let before = stamp(dir.path(), &file).unwrap();
        assert!(file.metadata().unwrap().modified().unwrap() < check.received);
        assert!(!check.unchanged(dir.path(), &before));
    }

    #[test]
    fn approval_depends_on_the_original_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("a");
        fs::write(&file, "first").unwrap();
        let check = pending("./a");
        let before = stamp(root, &file).unwrap();
        assert!(check.unchanged(root, &before));
        fs::write(&file, "second").unwrap();
        assert!(!check.unchanged(root, &before));
        fs::remove_file(&file).unwrap();
        assert!(!check.unchanged(root, &before));
        let absent = stamp(root, &file).unwrap();
        let check = pending("a");
        fs::write(root.join("other"), "untouched").unwrap();
        assert!(check.unchanged(root, &absent));
        fs::write(&file, "new").unwrap();
        assert!(!check.unchanged(root, &absent));
    }

    #[test]
    fn changes_before_the_journal_answer_invalidate_approval() {
        let dir = tempfile::tempdir().unwrap();
        let mut check = pending("a");
        check.received = SystemTime::UNIX_EPOCH;
        let file = dir.path().join("a");
        fs::write(&file, "later").unwrap();
        assert!(!check.unchanged(dir.path(), &stamp(dir.path(), &file).unwrap()));
        fs::remove_file(&file).unwrap();
        assert!(!check.unchanged(dir.path(), &stamp(dir.path(), &file).unwrap()));
    }

    #[test]
    fn unverified_targets_are_not_approvable() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("sub")).unwrap();
        for path in ["", ".", "..", "sub", "missing/../../outside", "../outside"] {
            assert!(stamp(root, Path::new(path)).is_none());
        }
        assert!(stamp(root, &root.parent().unwrap().join("outside")).is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root, root.join("alias")).unwrap();
            assert!(stamp(root, Path::new("alias/file")).is_none());
        }
    }
}
