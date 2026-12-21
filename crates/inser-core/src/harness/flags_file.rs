//! Les deux drapeaux que termorcharness ne laisse pas régler par la fenêtre (`harness_flag_set` les
//! refuse : host/termorcharness-host/src/modules.rs, `SETTABLE`) mais dont les objectifs et les
//! missions ont besoin : `runtime.goal` et `plan.auto-advance`. inser les écrit lui-même dans
//! `flags.json` du dossier de données du harness (`harness_status.dataDir`), au format de
//! termorcharness-core/src/flags.rs : un objet `{ "nom": true }`, clés triées, indenté. Rien d'autre
//! n'y change ; une copie du fichier est gardée à côté (`flags.json.bak`) avant chaque écriture,
//! l'écriture passe par un fichier temporaire renommé, et un fichier que le harness ne lirait pas
//! est refusé, jamais écrasé. Le harness le lit à son démarrage : il faut le redémarrer.
use crate::i18n::tr;
use crate::tr_format;
use serde::Serialize;
use serde_json::{Map, Value};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const FLAGS_FILE: &str = "flags.json";
pub const BACKUP_FILE: &str = "flags.json.bak";
/// Les seuls drapeaux que cette commande touche.
pub const FILE_FLAGS: &[&str] = &["runtime.goal", "plan.auto-advance"];

/// Ce qui a été fait : le fichier, sa copie d'avant (`None` : rien à copier, ou rien n'a changé).
#[derive(Debug, serde::Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Written {
    pub file: String,
    pub backup: Option<String>,
    /// `false` : le fichier disait déjà cela, il n'a pas été réécrit.
    pub changed: bool,
}

/// Les drapeaux de `text`, tels que le harness les lit (flags.rs, `read_file`) : un objet JSON dont
/// chaque valeur est un booléen. Les noms ne sont pas vérifiés ici (le harness les connaît).
fn parse(path: &Path, text: &str) -> Result<Map<String, Value>, String> {
    let refused = |why: String| {
        tr_format!(
                "Could not read {} ({why}). Nothing was written. Fix the file manually or remove it to restore defaults.",
                "{} est illisible ({why}) : rien n'est écrit. Corrige-le à la main, ou retire-le pour revenir aux défauts.",
            path.display()
        )
    };
    let value: Value = serde_json::from_str(text).map_err(|e| refused(e.to_string()))?;
    let Value::Object(map) = value else {
        return Err(refused(tr("Expected a JSON object { \"name\": true }", "objet JSON { \"nom\": true } attendu").into()));
    };
    if let Some((name, _)) = map.iter().find(|(_, on)| !on.is_boolean()) {
        return Err(refused(tr_format!("{name}: expected a boolean", "{name} : booléen attendu")));
    }
    Ok(map)
}

/// Allume (`Some(true)`), éteint (`Some(false)`) ou remet au défaut (`None`, la clé retirée) un des
/// `FILE_FLAGS` dans `<data_dir>/flags.json`.
pub(super) fn set_confirmed(data_dir: &Path, name: &str, on: Option<bool>, expected: Option<&str>) -> Result<Written, String> {
    if expected.is_some_and(|path| !data_dir.is_absolute() || data_dir.join(FLAGS_FILE).to_str() != Some(path) || path.chars().any(char::is_control)) {
        return Err(tr(
            "The Kernel settings file changed. Review the path and confirm again.",
            "Le fichier des réglages du Kernel a changé. Vérifie le chemin et confirme à nouveau.",
        ).into());
    }
    set(data_dir, name, on)
}

pub fn set(data_dir: &Path, name: &str, on: Option<bool>) -> Result<Written, String> {
    if !FILE_FLAGS.contains(&name) {
        return Err(tr_format!("Inser only writes {} to flags.json. Configure {name} separately", "Inser n'écrit que {} dans flags.json : {name} se règle ailleurs",
            FILE_FLAGS.join(tr(" and ", " et "))
        ));
    }
    let path = data_dir.join(FLAGS_FILE);
    let before = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(tr_format!("Could not read {} ({e}). Nothing was written", "{} est illisible ({e}) : rien n'est écrit",
                path.display()
            ))
        }
    };
    let mut flags = match &before {
        Some(text) => parse(&path, text)?,
        None => Map::new(),
    };
    let was = flags.get(name).cloned();
    match on {
        Some(on) => flags.insert(name.to_owned(), Value::Bool(on)),
        None => flags.remove(name),
    };
    let file = path.display().to_string();
    if flags.get(name) == was.as_ref() {
        return Ok(Written {
            file,
            backup: None,
            changed: false,
        });
    }
    let failed = |e: std::io::Error| tr_format!("Could not write {}: {e}", "{} non écrit : {e}", path.display());
    std::fs::create_dir_all(data_dir).map_err(failed)?;
    // La copie d'avant, à côté : écrite avant de toucher au fichier, ou rien ne change.
    let backup = match &before {
        Some(text) => {
            let backup = data_dir.join(BACKUP_FILE);
            write_whole(&backup, text.as_bytes()).map_err(|e| {
                tr_format!("Could not copy {} ({e}). Nothing was written", "copie de {} impossible ({e}) : rien n'est écrit",
                    path.display()
                )
            })?;
            Some(backup.display().to_string())
        }
        None => None,
    };
    // `Map` sans `preserve_order` est triée : le format que le harness écrit lui-même.
    let text = serde_json::to_string_pretty(&Value::Object(flags)).map_err(|e| e.to_string())?;
    write_whole(&path, format!("{text}\n").as_bytes()).map_err(failed)?;
    Ok(Written {
        file,
        backup,
        changed: true,
    })
}

/// Écrit `body` entier ou rien : un fichier temporaire du même dossier, synchronisé, puis renommé
/// (le renommage remplace le fichier existant, sous Windows aussi).
fn write_whole(file: &Path, body: &[u8]) -> std::io::Result<()> {
    let partial = partial_of(file);
    let written = (|| {
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&partial)?;
        out.write_all(body)?;
        out.sync_all()?;
        drop(out);
        std::fs::rename(&partial, file)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written
}

fn partial_of(file: &Path) -> PathBuf {
    let mut name = file.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    file.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(dir: &Path, name: &str) -> String {
        std::fs::read_to_string(dir.join(name)).unwrap()
    }

    #[test]
    fn refus_avant_ecriture_si_le_chemin_annonce_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("autre").join(FLAGS_FILE);
        assert!(set_confirmed(dir.path(), "runtime.goal", Some(true), other.to_str()).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        let file = dir.path().join(FLAGS_FILE);
        let result = set_confirmed(dir.path(), "runtime.goal", Some(true), file.to_str()).unwrap();
        assert_eq!(result.file, file.to_str().unwrap());
        assert!(file.is_file());
    }

    #[test]
    fn un_fichier_absent_est_cree_avec_le_seul_drapeau_sans_copie() {
        let dir = tempfile::tempdir().unwrap();
        let done = set(dir.path(), "runtime.goal", Some(true)).unwrap();
        assert!(done.changed);
        assert_eq!(done.backup, None);
        assert_eq!(read(dir.path(), FLAGS_FILE), "{\n  \"runtime.goal\": true\n}\n");
        assert!(!dir.path().join(BACKUP_FILE).exists());
    }

    #[test]
    fn le_reste_du_fichier_est_garde_et_l_ancien_copie_a_cote() {
        let dir = tempfile::tempdir().unwrap();
        let before = "{\"web.access\": true, \"engine.sandbox\": false}";
        std::fs::write(dir.path().join(FLAGS_FILE), before).unwrap();
        let done = set(dir.path(), "plan.auto-advance", Some(true)).unwrap();
        assert!(done.changed);
        assert_eq!(
            done.backup.as_deref(),
            Some(dir.path().join(BACKUP_FILE).display().to_string().as_str())
        );
        assert_eq!(read(dir.path(), BACKUP_FILE), before);
        let after: Value = serde_json::from_str(&read(dir.path(), FLAGS_FILE)).unwrap();
        assert_eq!(
            after,
            serde_json::json!({ "web.access": true, "engine.sandbox": false, "plan.auto-advance": true })
        );
        // Aucun fichier temporaire ne reste.
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
    }

    #[test]
    fn eteindre_puis_revenir_au_defaut_retire_la_cle() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FLAGS_FILE),
            "{\"runtime.goal\": true, \"web.access\": true}",
        )
        .unwrap();
        set(dir.path(), "runtime.goal", Some(false)).unwrap();
        let off: Value = serde_json::from_str(&read(dir.path(), FLAGS_FILE)).unwrap();
        assert_eq!(off, serde_json::json!({ "runtime.goal": false, "web.access": true }));
        set(dir.path(), "runtime.goal", None).unwrap();
        let reset: Value = serde_json::from_str(&read(dir.path(), FLAGS_FILE)).unwrap();
        assert_eq!(reset, serde_json::json!({ "web.access": true }));
        // La copie est celle d'avant la dernière écriture.
        let backup: Value = serde_json::from_str(&read(dir.path(), BACKUP_FILE)).unwrap();
        assert_eq!(backup, serde_json::json!({ "runtime.goal": false, "web.access": true }));
    }

    #[test]
    fn une_valeur_deja_la_ne_reecrit_rien() {
        let dir = tempfile::tempdir().unwrap();
        let before = "{ \"runtime.goal\": true }";
        std::fs::write(dir.path().join(FLAGS_FILE), before).unwrap();
        let done = set(dir.path(), "runtime.goal", Some(true)).unwrap();
        assert!(!done.changed);
        assert_eq!(read(dir.path(), FLAGS_FILE), before);
        assert!(!dir.path().join(BACKUP_FILE).exists());
        // Le défaut d'un fichier qui ne le nomme pas : rien non plus.
        assert!(!set(dir.path(), "plan.auto-advance", None).unwrap().changed);
    }

    #[test]
    fn un_fichier_illisible_est_refuse_et_garde_tel_quel() {
        for before in [
            "{ pas du json",
            "[\"runtime.goal\"]",
            "{\"runtime.goal\": \"on\"}",
        ] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join(FLAGS_FILE), before).unwrap();
            let refused = set(dir.path(), "runtime.goal", Some(true)).unwrap_err();
            assert!(refused.contains("Could not read"), "{refused}");
            assert!(refused.contains("Nothing was written"), "{refused}");
            assert_eq!(read(dir.path(), FLAGS_FILE), before);
            assert!(!dir.path().join(BACKUP_FILE).exists());
        }
    }

    #[test]
    fn un_autre_drapeau_est_refuse_sans_rien_lire() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FLAGS_FILE), "{ illisible").unwrap();
        let refused = set(dir.path(), "web.access", Some(true)).unwrap_err();
        assert!(refused.contains("runtime.goal and plan.auto-advance"), "{refused}");
        assert_eq!(read(dir.path(), FLAGS_FILE), "{ illisible");
    }
}
