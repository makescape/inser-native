//! Extrait de la surface utilisée. Une seule lecture du contrat alimente la synchronisation
//! explicite et le contrôle en présence d'un dépôt voisin.

use super::{
    BASH_ONLY, OURS, TYPES, called_methods, client_sources, complete_methods, method_drift,
    methods_of, type_drift, uncomment,
};
use crate::harness::client::BASH_METHODS;
use inser_core::harness::service::is_mutation;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const SNAPSHOT: &str = "src/harness/drift_tests/orcharness.json";
const SOURCE: &str =
    "https://github.com/makescape/orcharness (Copyright 2026 Makescape, Apache-2.0)";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Access {
    Reads,
    Works,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Snapshot {
    source: String,
    protocol: u64,
    kernel: BTreeMap<String, Access>,
    bash: BTreeSet<String>,
    types: BTreeMap<String, String>,
}

impl Snapshot {
    /// La même vérification de champs et de méthodes s'applique à l'extrait et au TypeScript.
    pub(super) fn typescript(&self) -> String {
        let union = self
            .kernel
            .keys()
            .map(|name| format!("\"{name}\""))
            .collect::<Vec<_>>()
            .join(" | ");
        let mut out = format!("export type HarnessMethod = {union};\n");
        for (name, body) in &self.types {
            out.push_str(&format!("export type {name} = {body};\n"));
        }
        out
    }

    fn check(&self) {
        assert_eq!(self.source, SOURCE);
        assert_eq!(self.protocol, 4, "Version RPC incompatible");
        let package = include_str!("../../../../inser-core/src/harness/package.rs");
        assert!(package.contains(&format!("const ORCHARNESS_RPC: u64 = {};", self.protocol)));
        let drift = authority_drift(&self.kernel, is_mutation);
        assert!(drift.is_empty(), "Droits RPC incohérents : {drift:?}");
        for method in BASH_METHODS.iter().chain(&BASH_ONLY) {
            assert!(self.bash.contains(*method), "{method} absent de Bash");
        }
    }
}

// Le Kernel distingue les appels qui peuvent démarrer ou modifier un travail pendant
// l'arrêt. Le service local réserve aussi ces opérations au client écrivain.
const WRITER_ONLY: &[&str] = &[
    "harness_close",
    "harness_engine_account_home",
    "harness_engine_maintenance",
    "harness_install_cancel",
    "harness_interrupt",
    "harness_login_cancel",
    "harness_login_code",
    "harness_login_device_code",
    "harness_login_url",
    "harness_mcp_disconnect",
    "harness_mcp_login_cancel",
    "harness_mcp_login_status",
    "harness_mcp_statuses",
    "harness_session_folder",
    "harness_stop",
    "harness_worktree_release_preview",
];

fn authority_drift(
    kernel: &BTreeMap<String, Access>,
    writer: impl Fn(&str) -> bool,
) -> Vec<String> {
    kernel
        .iter()
        .filter_map(|(name, access)| {
            let stricter = WRITER_ONLY.contains(&name.as_str());
            let works = *access == Access::Works;
            ((works && stricter) || writer(name) != (works || stricter)).then(|| name.clone())
        })
        .collect()
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{} : {e}", path.display()))
}

pub(super) fn reference() -> Snapshot {
    let path = Path::new(ROOT).join(SNAPSHOT);
    serde_json::from_str(&read(&path)).unwrap_or_else(|e| panic!("{} : {e}", path.display()))
}

fn checkout() -> Option<PathBuf> {
    if let Some(dir) =
        std::env::var_os("ORCHARNESS_DIR").or_else(|| std::env::var_os("TERMORCHARNESS_DIR"))
    {
        assert!(!dir.is_empty(), "Chemin Orcharness vide");
        return Some(PathBuf::from(dir));
    }
    let parent = Path::new(ROOT).join("../../..");
    ["orcharness", "termorcharness"]
        .map(|dir| parent.join(dir))
        .into_iter()
        .find(|dir| {
            dir.try_exists()
                .unwrap_or_else(|e| panic!("{} : {e}", dir.display()))
        })
}

/// Vérifie les deux inventaires complets avant de limiter l'extrait à ce qu'Inser appelle.
fn kernel_methods(source: &str, contract: &str) -> BTreeMap<String, Access> {
    let source = uncomment(source);
    let table = source
        .split_once("pub const METHODS:")
        .and_then(|(_, s)| s.split_once("= &["))
        .and_then(|(_, s)| s.split_once("];"))
        .expect("table METHODS du Kernel")
        .0;
    let row = Regex::new(r#"^(reads|works)\s*\(\s*"(harness_[a-z0-9_]+)"\s*\)$"#).expect("motif");
    let mut kernel = BTreeMap::new();
    for line in table.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let m = row
            .captures(line)
            .unwrap_or_else(|| panic!("Entrée de METHODS illisible : {line}"));
        let access = if &m[1] == "works" {
            Access::Works
        } else {
            Access::Reads
        };
        assert!(
            kernel.insert(m[2].to_owned(), access).is_none(),
            "{} en double",
            &m[2]
        );
    }
    let names = methods_of(contract).expect("HarnessMethod absent");
    let distinct: BTreeSet<_> = names.iter().collect();
    assert_eq!(
        distinct.len(),
        names.len(),
        "Méthode en double dans HarnessMethod"
    );
    let declared: BTreeSet<_> = kernel.keys().collect();
    let mismatch: Vec<_> = distinct.symmetric_difference(&declared).collect();
    assert!(
        mismatch.is_empty(),
        "HarnessMethod et METHODS divergent : {mismatch:?}"
    );
    let used = complete_methods();
    kernel.retain(|name, _| used.contains(name));
    kernel
}

fn bash_methods(source: &str) -> BTreeSet<String> {
    let source = uncomment(source);
    let arms =
        Regex::new(r#"(?m)^\s*((?:"harness_[a-z0-9_]+"\s*\|\s*)*"harness_[a-z0-9_]+")\s*=>"#)
            .expect("motif");
    arms.captures_iter(&source)
        .flat_map(|m| called_methods(&m[1]))
        .filter(|m| BASH_METHODS.contains(&m.as_str()) || BASH_ONLY.contains(&m.as_str()))
        .collect()
}

fn extract(root: &Path) -> Snapshot {
    let contract = uncomment(&read(&root.join("packages/harness-client/src/contract.ts")));
    let mut drift = method_drift(&client_sources(), &contract);
    drift.extend(type_drift(OURS, &contract));
    assert!(drift.is_empty(), "{} : {drift:#?}", root.display());
    let protocol = Regex::new(r"export\s+const\s+PROTOCOL_VERSION\s*=\s*(\d+)\s*;")
        .expect("motif")
        .captures(&contract)
        .expect("PROTOCOL_VERSION absent")[1]
        .parse()
        .expect("version RPC");
    let object = Regex::new(r"(?s)export\s+type\s+(\w+)\s*=\s*(\{[^;]*\})\s*;").expect("motif");
    let types = object
        .captures_iter(&contract)
        .filter(|m| TYPES.contains(&&m[1]) || &m[1] == "WorkerCapabilities")
        .map(|m| {
            (
                m[1].to_owned(),
                m[2].split_whitespace().collect::<Vec<_>>().join(" "),
            )
        })
        .collect();
    let snapshot = Snapshot {
        source: SOURCE.to_owned(),
        protocol,
        kernel: kernel_methods(&read(&root.join("rpc/src/methods.rs")), &contract),
        bash: bash_methods(&read(&root.join("bash/src/daemon.rs"))),
        types,
    };
    snapshot.check();
    let prices = root.join("kernel/core/src/harness/budget/openai-prices.json");
    assert!(
        read(&prices) == include_str!("../../../../inser-core/src/openai-prices.json"),
        "Recopier {} dans crates/inser-core/src/openai-prices.json",
        prices.display()
    );
    snapshot
}

#[test]
fn contrat_versionne_et_sources_voisines() {
    let pinned = reference();
    pinned.check();
    if let Some(root) = checkout() {
        let current = extract(&root);
        assert_eq!(
            pinned, current,
            "Extrait périmé, vérifier le changement puis lancer tools/orcharness-contract.sh --sync"
        );
    }
}

#[test]
#[ignore = "écriture explicite via tools/orcharness-contract.sh --sync"]
fn synchroniser() {
    assert_eq!(std::env::var("INSER_SYNC_RPC").as_deref(), Ok("1"));
    let root = checkout().expect("Définir ORCHARNESS_DIR pour synchroniser");
    let snapshot = extract(&root);
    let exported = snapshot.typescript();
    let mut drift = method_drift(&client_sources(), &exported);
    drift.extend(type_drift(OURS, &exported));
    assert!(drift.is_empty(), "Extrait incomplet : {drift:?}");
    let path = Path::new(ROOT).join(SNAPSHOT);
    let text = serde_json::to_string_pretty(&snapshot).expect("sérialisation") + "\n";
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().expect("dossier de l'extrait"))
        .expect("fichier temporaire");
    temp.write_all(text.as_bytes())
        .expect("écriture de l'extrait");
    temp.persist(&path)
        .unwrap_or_else(|e| panic!("{} : {e}", path.display()));
}

#[test]
fn un_changement_de_droits_est_signale() {
    let mut pinned = reference();
    for name in [
        "harness_mcp_gateway",
        "harness_activity",
        "harness_engine_account_home",
    ] {
        let changed = |m: &str| {
            if m == name {
                !is_mutation(m)
            } else {
                is_mutation(m)
            }
        };
        assert_eq!(authority_drift(&pinned.kernel, changed), [name]);
        let old = pinned.kernel[name];
        let new = if old == Access::Works {
            Access::Reads
        } else {
            Access::Works
        };
        pinned.kernel.insert(name.to_owned(), new);
        assert_eq!(authority_drift(&pinned.kernel, is_mutation), [name]);
        pinned.kernel.insert(name.to_owned(), old);
    }
}

#[test]
fn inventaires_du_kernel_et_de_bash_sans_depot_voisin() {
    let table = r#"
        pub const METHODS: &[Method] = &[
            // works("harness_inexistant"),
            reads("harness_engine_account_home"),
            works("harness_mcp_gateway"),
        ];
    "#;
    let contract =
        r#"export type HarnessMethod = "harness_mcp_gateway" | "harness_engine_account_home";"#;
    assert_eq!(
        kernel_methods(table, contract),
        BTreeMap::from([
            ("harness_engine_account_home".into(), Access::Reads),
            ("harness_mcp_gateway".into(), Access::Works),
        ])
    );
    let bash = r#"
        // "harness_mcp_reply" => {}
        "harness_mcp_serve" => {}
        "harness_send" | "harness_resume" => {}
    "#;
    assert_eq!(
        bash_methods(bash),
        BTreeSet::from([
            "harness_mcp_serve".into(),
            "harness_send".into(),
            "harness_resume".into()
        ])
    );
}

#[test]
#[should_panic(expected = "HarnessMethod et METHODS divergent")]
fn une_methode_uniquement_dans_le_typescript_ne_suffit_pas() {
    kernel_methods(
        "pub const METHODS: &[Method] = &[];",
        r#"export type HarnessMethod = "harness_mcp_gateway";"#,
    );
}
