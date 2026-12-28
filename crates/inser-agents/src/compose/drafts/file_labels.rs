//! Indications locales des pièces homonymes. Elles restent dans l’entrée privée
//! des fichiers et ne font jamais partie d'un DraftFile transmis au harness.
use super::{DraftFile, DraftsStore};
use serde_json::Value;
use std::path::Path;

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Folders(Vec<String>);

fn valid(part: &str) -> bool {
    !matches!(part, "" | "." | "..") && part.len() <= 64
        && !part.contains(['\\', '/', ':']) && !part.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn folder(path: &Path) -> String {
    let mut parts = Vec::new();
    for dir in path.ancestors().skip(1).take(2) {
        let Some(part) = dir.file_name().and_then(|name| name.to_str()).filter(|s| valid(s)) else { break };
        if matches!(dir.parent().and_then(Path::file_name).and_then(|s| s.to_str()), Some("Users" | "home")) {
            break;
        }
        parts.push(part);
    }
    parts.reverse();
    parts.join("/")
}

impl Folders {
    pub(super) fn read(raw: &Value, count: usize) -> Self {
        let Some(files) = raw.get("files").and_then(Value::as_array).filter(|rows| rows.len() == count) else {
            return Self::default();
        };
        Self(files.iter().map(|row| row.get("localFolder").and_then(Value::as_str)
            .filter(|s| s.len() <= 129 && s.split('/').count() <= 2 && s.split('/').all(valid))
            .unwrap_or_default().to_owned()).collect())
    }

    pub(super) fn write(&self, files: &[DraftFile]) -> Value {
        let mut raw = serde_json::to_value(files).unwrap_or(Value::Null);
        if let Some(rows) = raw.as_array_mut() {
            for (row, folder) in rows.iter_mut().zip(&self.0) {
                if !folder.is_empty() {
                    row["localFolder"] = Value::String(folder.clone());
                }
            }
        }
        raw
    }

    /// Une annulation peut insérer des pièces en tête ou les retirer. Seule
    /// l’égalité de la pièce entière permet de déplacer son indication.
    pub(super) fn follow(&mut self, before: &[DraftFile], after: &[DraftFile], removed: Option<usize>) {
        self.0.resize(before.len(), String::new());
        if let Some(i) = removed {
            self.0.remove(i);
        } else if before != after {
            let mut used = vec![false; before.len()];
            self.0 = after.iter().map(|file| {
                let found = before.iter().enumerate().position(|(i, old)| !used[i] && old == file);
                found.map(|i| {
                    used[i] = true;
                    self.0[i].clone()
                }).unwrap_or_default()
            }).collect();
        }
    }

    pub(super) fn join(&mut self, typed: &[DraftFile], saved: &[DraftFile], other: &Self) {
        self.0.resize(typed.len(), String::new());
        self.0.extend(saved.iter().zip(&other.0).filter(|(file, _)| !typed.contains(file)).map(|(_, label)| label.clone()));
    }
}

impl DraftsStore {
    /// Les chemins et les octets proviennent des mêmes lectures réussies.
    pub fn append_paths(&mut self, key: &str, files: Vec<(DraftFile, std::path::PathBuf)>, cx: &mut gpui_kit::Context<Self>) {
        let mut draft = self.draft(key);
        let mut folders = self.file_folders.remove(key).unwrap_or_default();
        folders.0.resize(draft.files.len(), String::new());
        for (file, path) in files {
            folders.0.push(folder(&path));
            draft.files.push(file);
        }
        self.set_draft(key, draft, cx);
        self.file_folders.insert(key.to_owned(), folders);
    }

    pub fn attachment_labels(&self, key: &str) -> Vec<String> {
        let Some(draft) = self.drafts.get(key) else { return vec![] };
        let folder = |i| self.file_folders.get(key).and_then(|f| f.0.get(i)).map(String::as_str).unwrap_or_default();
        let mut labels: Vec<_> = draft.files.iter().map(|file| file.name.clone()).collect();
        for (i, file) in draft.files.iter().enumerate() {
            if !draft.files.iter().enumerate().any(|(j, other)| i != j && file.name == other.name) {
                continue;
            }
            let mut same: Vec<_> = draft.files.iter().enumerate()
                .filter(|(j, other)| file.name == other.name && folder(i) == folder(*j)).collect();
            if same.first().is_none_or(|(j, _)| *j != i) { continue }
            let label = if folder(i).is_empty() { file.name.clone() } else { format!("{}/{}", folder(i), file.name) };
            if same.len() > 1 {
                // Sans provenance connue, conserver le numéro des contenus distincts
                // même si le brouillon a été réordonné.
                same.sort_by_key(|(_, f)| (f.size, &f.content));
                for (rank, (j, _)) in same.into_iter().enumerate() {
                    labels[j] = format!("#{} · {label}", rank + 1);
                }
            } else {
                labels[i] = label;
            }
        }
        labels
    }
}
