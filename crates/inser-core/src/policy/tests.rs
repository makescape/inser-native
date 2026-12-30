//! Le lecteur de règles sur les cas d'Orcharness, et ce que le fichier doit être. Rien n'est posé au
//! chemin de l'administrateur : chaque essai a son dossier, contrôlé depuis lui.

use super::*;
use crate::i18n::{with_language, Language};
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

const CASES: &str = include_str!("cases.json");

struct Place {
    _dir: tempfile::TempDir,
    source: Source,
}

fn mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn place(text: Option<&str>) -> Place {
    let dir = tempfile::tempdir().unwrap();
    let top = dir.path().canonicalize().unwrap();
    mode(&top, 0o755);
    let owner = std::fs::metadata(&top).unwrap().uid();
    let folder = top.join("Inser");
    std::fs::create_dir(&folder).unwrap();
    mode(&folder, 0o755);
    let path = folder.join("policy.json");
    if let Some(text) = text {
        std::fs::write(&path, text).unwrap();
        mode(&path, 0o644);
    }
    Place { _dir: dir, source: Source { path, owner, top } }
}

const FINE: &str = r#"{"schema": 1, "organization": "Exemple", "engines": ["claude"], "remote": "off", "updates": "off"}"#;

/// Le même fichier donne le même état, la même clé fautive et les mêmes refus aux trois lecteurs.
#[test]
fn chaque_cas_d_orcharness_donne_le_meme_resultat() {
    let cases: Value = serde_json::from_str(CASES).unwrap();
    let cases = cases["cases"].as_array().unwrap();
    assert!(cases.len() > 40);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let place = place(case["file"].as_str());
        let view = read_at(&place.source);
        let said = serde_json::to_value(&view).unwrap();
        assert_eq!(said["state"], case["state"], "{name} : {said}");
        assert_eq!(said["problem"]["key"], case["problem"], "{name} : {said}");
        for asked in case["starts"].as_array().unwrap() {
            let (engine, connection) = (asked["engine"].as_str().unwrap(), asked["connection"].as_str().unwrap());
            let engine = if connection == "account" { engine.to_owned() } else { format!("{engine}:{connection}") };
            let mode = PolicyMode::parse(asked["mode"].as_str().unwrap()).unwrap();
            let refused = match (&view.rules, view.state) {
                (Some(rules), _) => rules.refused(&engine, mode, !asked["unconfined"].is_null()),
                (None, PolicyState::Invalid) => Some("invalid"),
                _ => None,
            };
            assert_eq!(refused, asked["refused"].as_str(), "{name} : {asked}");
        }
    }
}

#[test]
fn les_cas_sont_ceux_du_depot_voisin() {
    let folder = std::env::var_os("ORCHARNESS_DIR").map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../orcharness"));
    let Ok(theirs) = std::fs::read_to_string(folder.join("rpc/policy/cases.json")) else { return };
    assert_eq!(CASES, theirs, "copier rpc/policy/cases.json d'Orcharness dans crates/inser-core/src/policy/cases.json");
}

#[test]
fn un_fichier_qui_n_est_pas_a_l_administrateur_est_illisible() {
    let says = |place: &Place, says: &str| {
        let view = read_at(&place.source);
        let problem = view.problem.unwrap_or_else(|| panic!("{says} : accepté"));
        assert_eq!((view.state, problem.key.as_str()), (PolicyState::Invalid, "file"));
        assert!(problem.reason.contains(says), "{says} : {}", problem.reason);
    };
    let fine = place(Some(FINE));
    assert_eq!(read_at(&fine.source).state, PolicyState::Applied);
    mode(&fine.source.path, 0o666);
    says(&fine, "can be changed by another account");
    mode(&fine.source.path, 0o000);
    if std::fs::read(&fine.source.path).is_err() {
        says(&fine, "cannot be read");
    }

    let mut owned = place(Some(FINE));
    owned.source.owner += 1;
    says(&owned, "does not belong to the administrator");

    let open = place(Some(FINE));
    mode(open.source.path.parent().unwrap(), 0o777);
    says(&open, "can be changed by another account");

    let linked = place(None);
    let real = linked.source.top.join("ailleurs.json");
    std::fs::write(&real, FINE).unwrap();
    symlink(&real, &linked.source.path).unwrap();
    says(&linked, "is a link");

    says(&place(Some(&format!("{FINE}{}", " ".repeat(64 * 1024)))), "over 64 KiB");
}

#[test]
fn ce_qu_inser_fait_seul_se_ferme_avec_sa_raison() {
    let fermes = read_at(&place(Some(FINE)).source);
    with_language(Language::French, || {
        assert_eq!(updates_in(&fermes).unwrap_err(), "Exemple n’autorise pas les mises à jour depuis Inser.");
        assert_eq!(remote_in(&fermes).unwrap_err(), "Exemple n’autorise pas l’accès à distance à cet ordinateur.");
    });
    with_language(Language::English, || assert_eq!(updates_in(&fermes).unwrap_err(), "Exemple does not allow updates from Inser."));
    // Sans la clé, ou sans fichier, rien n'est fermé ; illisible, tout l'est.
    for text in [Some(r#"{"schema": 1, "organization": "Exemple"}"#), None] {
        let view = read_at(&place(text).source);
        assert!(updates_in(&view).is_ok() && remote_in(&view).is_ok());
    }
    let coupe = read_at(&place(Some("{\"schema\": 1, \"engines\"")).source);
    with_language(Language::French, || assert!(updates_in(&coupe).unwrap_err().starts_with("Règles de l’organisation illisibles (file).")));
    assert!(remote_in(&coupe).is_err());
}

/// La variable d'un scénario n'atteint que l'application pilotée : sans la feature, elle n'est pas lue.
#[test]
fn une_construction_publiee_ignore_inser_policy_file() {
    let source = include_str!("../policy.rs");
    let at = source.find("std::env::var_os(\"INSER_POLICY_FILE\")").unwrap();
    assert_eq!(source.matches("var_os(").count(), 1, "aucune autre variable ne désigne les règles");
    let before = &source[..at];
    let gate = before.rfind("#[cfg(all(feature = \"automation\"").unwrap();
    assert!(before[gate..].lines().count() <= 2, "la lecture suit immédiatement sa condition");
    #[cfg(not(feature = "automation"))]
    assert_eq!(Source::current(), Source::system());
}
