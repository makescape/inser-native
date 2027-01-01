//! La décision est liée aux chemins affichés et au manifeste du paquet vérifié.
//! Le verrou de démarrage du harness sérialise la consommation du choix.
use super::super::{self as harness, Daemon, HarnessState, lock, package};
use super::{Availability, convert, inspect, recover};
use crate::i18n::tr;
use crate::tr_format;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub build: String,
    bash: PathBuf,
    manifest: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Copy,
    Separate,
}

#[derive(Default)]
pub(in crate::harness) struct Gate {
    offer: Option<Offer>,
    choice: Option<Decision>,
    cancel: Option<Arc<AtomicBool>>,
    error: Option<String>,
}

fn legacy() -> Option<PathBuf> {
    // Une préversion ne propose aucune reprise depuis le profil personnel.
    if crate::LOCAL_PREVIEW {
        return None;
    }
    if let Some(dir) = std::env::var_os("TERMORCHARNESS_DATA").filter(|p| !p.to_string_lossy().trim().is_empty()) {
        return Some(PathBuf::from(dir));
    }
    if cfg!(test) || std::env::var_os("INSER_E2E_ROOT").is_some() {
        return None;
    }
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemDrive").unwrap_or_else(|| "C:".into());
        Some(PathBuf::from(root).join(r"\termorcharness"))
    }
    #[cfg(not(windows))]
    dirs::home_dir().map(|home| home.join("Library/Application Support/termorcharness"))
}

fn pending() -> String {
    tr("Choose how to open your termorcharness profile.", "Choisis comment ouvrir ton profil termorcharness.").into()
}

impl HarnessState {
    /// Lecture sans disque depuis la fenêtre. La dernière erreur concerne exactement cette offre.
    pub fn recovery_offer(&self) -> Option<(Offer, Option<String>)> {
        let gate = lock(&self.recovery);
        gate.offer.clone().map(|o| (o, gate.error.clone()))
    }

    /// Une deuxième fenêtre ne remplace jamais une décision déjà en cours.
    pub fn choose_recovery(&self, seen: &Offer, choice: Decision) -> bool {
        let mut gate = lock(&self.recovery);
        if gate.offer.as_ref() != Some(seen) || gate.cancel.is_some() || self.closing.load(Ordering::SeqCst) {
            return false;
        }
        gate.choice = Some(choice);
        gate.error = None;
        gate.cancel = Some(Arc::new(AtomicBool::new(false)));
        true
    }

    pub fn cancel_recovery(&self) {
        if let Some(stop) = &lock(&self.recovery).cancel {
            stop.store(true, Ordering::SeqCst);
        }
    }

    pub(in crate::harness) fn profile_decision(&self, installed: &package::Installed) -> Result<Option<String>, String> {
        let mut previous = std::mem::take(&mut *lock(&self.recovery));
        if installed.rpc_protocol != package::ORCHARNESS_RPC {
            return Ok(None);
        }
        let Some(source) = legacy() else { return Ok(None) };
        if !super::legacy(&source)? {
            return Ok(None);
        }
        let packages = self.packages_dir.as_deref();
        let data = |env, folder| harness::profile_dir(packages, std::env::var_os(env).as_deref(), folder);
        let destination = data(harness::KERNEL_DATA, harness::KERNEL_PROFILE)?;
        let bash = data(harness::BASH_DATA, harness::BASH_PROFILE)?;
        match inspect(&source, &destination, &bash)? {
            Availability::NoLegacy => return Ok(None),
            Availability::Coexist => {
                return Ok(Some(tr_format!(
                    "Using the Kernel profile in {}. The termorcharness profile is still in {}. Their sessions stay separate.",
                    "Profil Kernel utilisé dans {}. L'ancien profil termorcharness reste dans {}. Les sessions restent séparées.",
                    destination.display(), source.display()
                )));
            }
            Availability::Offered => {}
        }
        let offer = Offer { source, destination, bash, build: installed.build.clone(), manifest: installed.manifest.clone() };
        let same = previous.offer.as_ref() == Some(&offer);
        let action = if same { previous.choice.take().zip(previous.cancel.clone()) } else { None };
        {
            let mut gate = lock(&self.recovery);
            gate.offer = Some(offer.clone());
            if same {
                gate.error = previous.error;
                gate.cancel = previous.cancel;
            }
        }
        let Some((decision, cancel)) = action else { return Err(pending()) };
        let result = if self.closing.load(Ordering::SeqCst) || cancel.load(Ordering::SeqCst) {
            Err(tr("Recovery cancelled.", "Reprise annulée.").to_owned())
        } else if decision == Decision::Separate {
            Ok(tr("Starting separately. Your termorcharness profile is unchanged.", "Démarrage séparé. Le profil termorcharness reste intact.").to_owned())
        } else {
            copy_profile(&offer, installed, &cancel)
        };
        let mut gate = lock(&self.recovery);
        match result {
            Ok(message) => {
                *gate = Gate::default();
                Ok(Some(message))
            }
            Err(error) => {
                gate.cancel = None;
                gate.error = Some(error.clone());
                Err(error)
            }
        }
    }
}

fn rejected() -> String {
    tr(
        "The Kernel could not verify the copied profile and sessions. Nothing was activated. Close both harnesses and try again.",
        "Le Kernel n'a pas pu vérifier le profil copié et ses sessions. Rien n'a été activé. Ferme les deux harnesses et réessaie.",
    ).into()
}

/// Les SHA-256 des binaires du Kernel avec lesquels la reprise d'un profil 0.2.23 a été
/// vérifiée, par build. Une recompilation du même commit change l'empreinte : le paquet du tag
/// public v0.6.8 (`d90e…`) n'est pas celui qui avait servi avant sa publication (`fde9…`).
fn verified_kernels(build: &str) -> &'static [&'static str] {
    match build {
        "0.1.7+5e09c64" => &["617ec07b11cf847e2cfce1ce7df18d7596f40cfe925ade9a1524725060bd6f57"],
        "0.1.6+2b0f021" => &["f617c08e37d09388de34d7b4912203ecd38aa4df33027ee65327dd428d9c3189"],
        "0.1.5+e750507" => &["d9d42ead1abb0a0565204ef673ded1e16c5eff4037f844b4c431664793492845"],
        "0.0.2+0c89134" => &["0e30e26d63900b7c8f1920cc581f79cb1a94865484972b01344da96cf978a3e7"],
        "0.0.1+31dc783" => &["f44fa2c5c4e0ef5de22f201702be95f2556991ba55069b131db048e320614e4d"],
        "0.6.1+7ce6881" => &["0109c5c9d13e4b490d57a4e0bcc8ed3d2e1ca1bbea9a4cab498fd5cbabdf1dd9"],
        "0.6.8+9a6a084" => &[
            "d90eedfea31c0636df4c7d4c6c92a6ae4c138e159ab4068d62e6a9dcc2f7b310",
            "fde9e0164b75f7a174c3e0e7624e5ccddd5d22b26fde1fbad3d5e0824253b222",
        ],
        _ => &[],
    }
}

fn copy_profile(offer: &Offer, installed: &package::Installed, cancel: &AtomicBool) -> Result<String, String> {
    // Une mise à jour ordinaire ne suffit pas pour autoriser une nouvelle combinaison de migration.
    let digests = verified_kernels(&installed.build);
    if digests.is_empty()
        || installed.id != "orcharness"
        || !digests.contains(&crate::catalog::sha256_of(&installed.program)?.as_str())
    {
        return Err(tr(
            "Use a Kernel verified for this migration or an Orcharness conversion tool. Nothing was copied.",
            "Utilise un Kernel vérifié pour cette migration ou un outil de conversion Orcharness. Rien n'a été copié.",
        ).into());
    }
    copy_and_verify(offer, installed, cancel)
}

fn copy_and_verify(offer: &Offer, installed: &package::Installed, cancel: &AtomicBool) -> Result<String, String> {
    let destination = super::real(&offer.destination)?;
    recover(&offer.source, &offer.destination, &offer.bash, cancel, |copy| {
        let ids = convert::prepare(copy, &offer.source, &destination)?;
        if cancel.load(Ordering::SeqCst) {
            return Ok(());
        }
        verify_copy(installed, copy, &ids)
    })?;
    Ok(tr(
        "Copy verified. New turns stay with the Kernel. Check any accounts that need you to sign in again.",
        "Copie vérifiée. Les nouveaux tours restent dans le Kernel. Vérifie les comptes à reconnecter.",
    ).to_owned())
}

fn verify_copy(installed: &package::Installed, copy: &Path, ids: &[String]) -> Result<(), String> {
    let mut command = Command::new(&installed.program);
    command.arg("--stdio").env(harness::KERNEL_DATA, copy).env("ORCHARNESS_KERNEL_MODEL_CATALOG", "off");
    // Pas de journal de diagnostic pour un essai d'ouverture de données privées.
    let daemon = Daemon::start(&mut command, Path::new("/dev/null"), None).map_err(|_| rejected())?;
    let result = (|| {
        let status = daemon.answers(None, installed.rpc_protocol, harness::PROBE_LIMIT)?.ok_or_else(rejected)?;
        if status["available"] != true
            || status["dataDir"].as_str().and_then(|d| Path::new(d).canonicalize().ok()).as_deref() != Some(copy)
            || daemon.call("server_version", Value::Null)? != installed.build
        {
            return Err(rejected());
        }
        let sessions = daemon.call("harness_sessions", json!({"includeArchived":true}))?;
        let rows = sessions.as_array().ok_or_else(rejected)?;
        let mut found = rows.iter().map(|s| s["taskId"].as_str().ok_or_else(rejected)).collect::<Result<Vec<_>, _>>()?;
        found.sort();
        if found != ids || rows.iter().any(|s| s["engine"] != "codex") {
            return Err(rejected());
        }
        for method in ["harness_mcp_servers", "harness_flags", "harness_trusted_projects", "harness_provider_instances"] {
            daemon.call(method, json!({}))?;
        }
        daemon.call("harness_engine_accounts", json!({"engine":"codex"}))?;
        Ok(())
    })();
    daemon.stop(Duration::from_secs(5));
    result.map_err(|_| rejected())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_consent_for_the_same_manifest_and_paths_can_be_pending() {
        let state = HarnessState::new(None);
        let mut offer = Offer {
            source: "source".into(), destination: "destination".into(), build: "build".into(),
            bash: "bash".into(), manifest: "current".into(),
        };
        assert!(!state.choose_recovery(&offer, Decision::Copy));
        lock(&state.recovery).offer = Some(offer.clone());
        offer.manifest = "previous".into();
        assert!(!state.choose_recovery(&offer, Decision::Copy));
        offer.manifest = "current".into();
        assert!(state.choose_recovery(&offer, Decision::Copy));
        assert!(!state.choose_recovery(&offer, Decision::Separate));
        state.cancel_recovery();
        assert!(lock(&state.recovery).cancel.as_ref().unwrap().load(Ordering::SeqCst));
        state.shutdown();
        assert!(!state.choose_recovery(&offer, Decision::Copy));
    }

    /// Changer d'épingle sans vérifier la reprise la ferait refuser à tout profil vierge.
    #[test]
    fn the_pinned_kernel_is_a_verified_recovery_target() {
        assert!(!verified_kernels(harness::KERNEL_BUILD).is_empty(), "{}", harness::KERNEL_BUILD);
        assert!(verified_kernels("0.6.9+0000000").is_empty());
    }

    /// Le contrôle réel d'une combinaison de reprise, à rejouer avant d'ajouter une empreinte à
    /// [`verified_kernels`] : un profil 0.2.23 fictif (une session Codex en dossier simple) est
    /// copié, converti, puis ouvert par le vrai Kernel du paquet extrait dans
    /// `INSER_REAL_KERNEL`. Les profils sont sous un dossier temporaire neuf ; le Kernel, lui,
    /// tourne avec l'environnement de l'appelant, comme dans l'app (il peut y lire les réglages
    /// des moteurs). Il prouve que la session est retrouvée, pas qu'un tour y reprend.
    #[cfg(unix)]
    #[test]
    #[ignore = "Kernel réel : INSER_REAL_KERNEL=<dossier du paquet extrait>"]
    fn real_kernel_opens_a_converted_0_2_23_profile() {
        exercise_conversion(false);
    }

    /// Une préversion peut être évaluée avant inscription de son empreinte.
    /// On prouve d'abord le refus du chemin de production sur cette même copie.
    #[cfg(unix)]
    #[test]
    #[ignore = "Paquet candidat local dans INSER_REAL_KERNEL et profil synthétique"]
    fn preview_candidate_converts_a_fixture_only_after_proving_the_production_refusal() {
        exercise_conversion(true);
    }

    #[cfg(unix)]
    fn exercise_conversion(candidate: bool) {
        use std::os::unix::fs::PermissionsExt;
        let package = PathBuf::from(std::env::var_os("INSER_REAL_KERNEL").expect("INSER_REAL_KERNEL"));
        let manifest: Value = serde_json::from_slice(&std::fs::read(package.join("harness.json")).unwrap()).unwrap();
        let installed = package::Installed {
            id: manifest["id"].as_str().unwrap().into(),
            name: manifest["name"].as_str().unwrap().into(),
            build: manifest["version"].as_str().unwrap().into(),
            rpc_protocol: manifest["rpcProtocol"].as_u64().unwrap(),
            program: package.join(manifest["launch"]["program"].as_str().unwrap()),
            args: Vec::new(),
            source: "local",
            warning: None,
            manifest: String::new(),
            dir: package.clone(),
            bash: None,
        };
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let source = root.join("termorcharness");
        let data = root.join("inser");
        let write = |path: PathBuf, bytes: &[u8]| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        };
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::create_dir(&data).unwrap();
        write(source.join(".termorcharness-data-owner"), b"termorcharness data directory v1\n");
        write(source.join("termorcharnessd.lock"), b"");
        write(source.join("repos/folder-0123456789abcdef/HEAD"), b"ref: refs/heads/main\n");
        write(source.join("mcp.json"), br#"{"mcpServers":{"inert":{"command":"/usr/bin/false","args":["offline"],"disabled":true}}}"#);
        let db = rusqlite::Connection::open(source.join("journal.sqlite3")).unwrap();
        // Les colonnes du journal réel : le Kernel lit `ts_ms` et `turn`.
        db.execute_batch(
            "PRAGMA user_version=1; CREATE TABLE events(seq INTEGER PRIMARY KEY AUTOINCREMENT, ts_ms INTEGER NOT NULL, \
             task_id TEXT NOT NULL, turn INTEGER, kind TEXT NOT NULL, payload TEXT NOT NULL)",
        ).unwrap();
        let created = json!({
            "termorcharnessVersion":"0.2.23", "instance":"codex", "account":"default", "commonDir":null, "inPlace":true,
            "worktree":root.join("project"), "repo":root.join("project"), "gitDir":source.join("repos/folder-0123456789abcdef"),
            "checkpointRef":"refs/termorcharness/checkpoints/test",
        });
        db.execute("INSERT INTO events VALUES(1,1765000000000,'test',NULL,'task.created',?1)", [created.to_string()]).unwrap();
        // Le Kernel lit le moteur d'une session dans l'événement d'isolation de son premier tour.
        db.execute("INSERT INTO events VALUES(2,1765000000001,'test',1,'engine.codex.isolation',?1)", [json!({"isolation":"kernel"}).to_string()]).unwrap();
        drop(db);
        let offer = Offer {
            source, destination: data.join("orcharness"), build: installed.build.clone(),
            bash: data.join("orcharness-bash"), manifest: String::new(),
        };
        let cancel = AtomicBool::new(false);
        let said = if candidate {
            assert_eq!(installed.id, "orcharness");
            assert_eq!(installed.rpc_protocol, package::ORCHARNESS_RPC);
            assert!(installed.build.starts_with("0.0.") || installed.build.starts_with("0.1."));
            assert_eq!(installed.program, package.join("bin/orcharness-kerneld"));
            assert!(verified_kernels(&installed.build).is_empty());
            assert!(copy_profile(&offer, &installed, &cancel).is_err());
            assert!(!offer.destination.exists());
            copy_and_verify(&offer, &installed, &cancel).unwrap()
        } else {
            copy_profile(&offer, &installed, &cancel).unwrap()
        };
        assert!(said.contains("verified") || said.contains("vérifiée"), "{said}");
        assert!(offer.destination.join("journal.sqlite3").is_file());
    }
}
