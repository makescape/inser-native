//! Seul le binaire piloté et lancé avec INSER_E2E_ROOT contrôle le profil de
//! chaque tour. La preuve appartient à la connexion, jamais au nom du paquet.

use super::{HarnessKind, HarnessState, Launched, BASH_PROFILE, KERNEL_PROFILE};
use crate::i18n::tr;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(super) struct Observation {
    generation: u64,
    result: Option<Result<Profile, &'static str>>,
}

struct Profile {
    family: &'static str,
    rpc: u64,
    path: Option<PathBuf>,
    fallback: bool,
}

impl Profile {
    fn read(value: &Value, launch: &Launched, protocol: Option<u64>) -> Result<Self, &'static str> {
        let invalid = tr("Unverified harness family", "Famille du harness non vérifiée");
        if value["available"] != true {
            return Err(tr("Harness unavailable", "Harness indisponible"));
        }
        let rpc = match value.get("rpcProtocol") {
            Some(v) => v.as_u64().ok_or(invalid)?,
            // Certains paquets historiques ne publient que la version du manifeste.
            None => protocol.filter(|v| matches!(v, 1 | 2)).ok_or(invalid)?,
        };
        if protocol.is_some_and(|declared| declared != rpc) {
            return Err(invalid);
        }
        let bash = value["version"].as_str().and_then(|v| v.split_whitespace().next()) == Some(super::BASH_DAEMON);
        let family = match (launch.kind, rpc, bash) {
            (HarnessKind::Bash, 4, true) => "bash",
            (HarnessKind::Kernel, 4, false) => "kernel",
            (HarnessKind::Kernel, 1 | 2, false) => "legacy",
            _ => return Err(invalid),
        };
        Ok(Self {
            family,
            rpc,
            path: value["dataDir"].as_str().map(PathBuf::from),
            fallback: launch.notice.is_some(),
        })
    }

    fn isolated(&self, root: &Path) -> bool {
        let folder = match self.family {
            "kernel" => KERNEL_PROFILE,
            "bash" => BASH_PROFILE,
            "legacy" => "harness",
            _ => return false,
        };
        let Some(dir) = self.path.as_ref().filter(|d| d.is_absolute() && d.is_dir()) else { return false };
        let (Ok(base), Ok(actual)) = (root.canonicalize(), dir.canonicalize()) else { return false };
        // Résoudre la racine (/var → /private/var), jamais un fils qui pointerait
        // lui-même hors du scénario ou vers le profil d'une autre famille.
        root.is_absolute() && actual == base.join(folder)
    }
}

impl Observation {
    pub(super) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.result = None;
    }

    pub(super) fn begin(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    pub(super) fn finish(&mut self, generation: u64, status: Option<&Value>, launch: Option<&Launched>, rpc: Option<u64>) {
        if self.generation == generation {
            self.result = Some(match status.zip(launch) {
                Some((value, launch)) => Profile::read(value, launch, rpc),
                None => Err(tr("Missing harness status", "Statut du harness absent")),
            });
        }
    }

    pub(super) fn allows(&self, root: &Path) -> bool {
        self.result.as_ref().and_then(|r| r.as_ref().ok()).is_some_and(|p| p.isolated(root))
    }
}

impl HarnessState {
    /// Lecture sans RPC pour le pont de test. N'expose ni session ni compte.
    pub fn automation_profile(&self, epoch: u64) -> Value {
        if self.test_root.is_none() {
            return json!({"state":"failed", "reason":"INSER_E2E_ROOT"});
        }
        let Ok(current) = self.daemon.try_lock() else { return json!({"state":"pending"}) };
        let Some(daemon) = current.as_ref().filter(|d| d.is_alive()) else { return json!({"state":"pending"}) };
        let Ok(observation) = daemon.test_profile.try_lock() else { return json!({"state":"pending"}) };
        match &observation.result {
            None => json!({"state":"pending"}),
            Some(Err(reason)) => json!({"state":"failed","reason":reason}),
            Some(Ok(p)) => json!({"state":"ready","epoch":epoch,"family":p.family,"rpcProtocol":p.rpc,
                                  "dataDir":p.path,"fallback":p.fallback}),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::{harness_call, lock, Daemon, HarnessKind, HarnessState, Launched};
    use serde_json::{json, Value};
    use std::{fs, path::Path, process::Command, sync::Arc, time::Duration};

    fn session(root: &Path, profile: &Path, protocol: u32, kind: HarnessKind) -> Arc<HarnessState> {
        let version = if kind == HarnessKind::Bash { "orcharness-bash 0.2.0" } else { "0.6.1" };
        let status = json!({"available": true, "rpcProtocol": protocol, "version": version, "dataDir": profile});
        let script = r#"while IFS= read -r line; do
            id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
            case "$line" in
                *'"harness_status"'*) result="$STATUS" ;;
                *) echo sent >> "$SENT"; result=null ;;
            esac
            printf '{"id":%s,"result":%s}\n' "$id" "$result"
        done"#;
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg(script).env("STATUS", status.to_string()).env("SENT", root.join("sent"));
        let daemon = Daemon::start(&mut command, &root.join("test.log"), None).unwrap();
        let state = HarnessState { test_root: Some(root.into()), ..HarnessState::default() };
        *lock(&state.daemon) = Some(Arc::new(daemon));
        *lock(&state.launched) = Some(Launched {
            kind, version: (protocol == 4).then(|| version.into()), bash: kind == HarnessKind::Bash, notice: None,
        });
        Arc::new(state)
    }

    fn call(state: &Arc<HarnessState>, method: &str) -> Result<Value, String> {
        tokio::runtime::Builder::new_current_thread().build().unwrap()
            .block_on(harness_call(state, method.into(), Value::Null))
    }

    #[test]
    fn chaque_famille_garde_son_profil_et_son_protocole() {
        let root = tempfile::tempdir().unwrap();
        for (family, folder, protocol, kind) in [
            ("legacy", "harness", 2, HarnessKind::Kernel),
            ("kernel", "orcharness", 4, HarnessKind::Kernel),
            ("bash", "orcharness-bash", 4, HarnessKind::Bash),
        ] {
            let path = root.path().join(folder);
            fs::create_dir(&path).unwrap();
            let state = session(root.path(), &path, protocol, kind);
            assert!(call(&state, "harness_steer").is_err());
            assert_eq!(state.automation_profile(1), json!({"state": "pending"}));
            if family == "kernel" {
                lock(&state.launched).as_mut().unwrap().notice = Some("repli".into());
            }
            call(&state, "harness_status").unwrap();
            assert_eq!(state.automation_profile(8), json!({
                "state": "ready", "epoch": 8, "family": family, "rpcProtocol": protocol,
                "dataDir": path, "fallback": family == "kernel",
            }));
            call(&state, "harness_start").unwrap();
            state.shutdown();
        }
    }

    #[test]
    fn le_statut_tardif_ne_retablit_pas_une_preuve_invalidee() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("harness");
        fs::create_dir(&data).unwrap();
        let mut observed = super::Observation::default();
        let launch = Launched { kind: HarnessKind::Kernel, version: None, bash: false, notice: None };
        let status = json!({"available": true, "dataDir": data});
        let first = observed.begin();
        let second = observed.begin();
        observed.finish(second, Some(&status), Some(&launch), Some(2));
        assert!(observed.allows(root.path()));
        observed.finish(first, None, None, None);
        assert!(observed.allows(root.path()));
        observed.invalidate();
        observed.finish(second, Some(&status), Some(&launch), Some(2));
        assert!(!observed.allows(root.path()));
        for invalid in [
            json!({"available": true}),
            json!({"available": false, "dataDir": data}),
            json!({"available": true, "dataDir": data, "rpcProtocol": 4}),
        ] {
            let id = observed.begin();
            observed.finish(id, Some(&invalid), Some(&launch), Some(2));
            assert!(!observed.allows(root.path()));
        }
    }

    #[test]
    fn aucune_emission_vers_un_profil_frere_ou_exterieur() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let sibling = root.path().join("orcharness-bash");
        fs::create_dir(&sibling).unwrap();
        for path in [sibling.as_path(), outside.path()] {
            let state = session(root.path(), path, 4, HarnessKind::Kernel);
            call(&state, "harness_status").unwrap();
            let refused = call(&state, "harness_start").is_err();
            state.shutdown();
            assert!(refused && !root.path().join("sent").exists());
        }
    }

    #[test]
    fn une_relance_exige_une_nouvelle_preuve_et_un_lien_sortant_est_refuse() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("orcharness");
        fs::create_dir(&data).unwrap();
        let state = session(root.path(), &data, 4, HarnessKind::Kernel);
        call(&state, "harness_status").unwrap();
        call(&state, "harness_start").unwrap();
        let replacement = session(root.path(), &data, 4, HarnessKind::Kernel);
        let old = lock(&state.daemon).replace(lock(&replacement.daemon).take().unwrap()).unwrap();
        old.stop(Duration::from_secs(2));
        let stale = call(&state, "harness_resume");
        call(&state, "harness_status").unwrap();
        call(&state, "harness_resume").unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::remove_dir(&data).unwrap();
        std::os::unix::fs::symlink(outside.path(), &data).unwrap();
        let escaped = call(&state, "harness_send");
        state.shutdown();
        assert!(stale.is_err() && escaped.is_err());
        assert_eq!(fs::read_to_string(root.path().join("sent")).unwrap(), "sent\nsent\n");
    }
}
