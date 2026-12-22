//! Les libellés des réglages ne nomment plus l'ancien harness termorcharness : un texte
//! visible dit « le harness », ou le nom donné par le protocole connecté
//! (`inser_agents::settings::flags::harness_name`). Seules restent les exceptions de
//! compatibilité écrites dans le README (variable `TERMORCHARNESS_FLAGS` d'un daemon RPC 2,
//! ancienne clé MCP `termorcharness.network`, reprise d'un profil termorcharness).

/// Les sources des pages et briques qui portent des libellés, sans leurs tests.
const SOURCES: &[(&str, &str)] = &[
    ("pages/archived.rs", include_str!("pages/archived.rs")),
    ("pages/budgets.rs", include_str!("pages/budgets.rs")),
    ("pages/engine_setup.rs", include_str!("pages/engine_setup.rs")),
    ("pages/engines.rs", include_str!("pages/engines.rs")),
    ("pages/flags.rs", include_str!("pages/flags.rs")),
    ("pages/harness.rs", include_str!("pages/harness.rs")),
    ("pages/mcp.rs", include_str!("pages/mcp.rs")),
    ("pages/opencode.rs", include_str!("pages/opencode.rs")),
    ("pages/providers.rs", include_str!("pages/providers.rs")),
    ("pages/schedules.rs", include_str!("pages/schedules.rs")),
    ("pages/trust.rs", include_str!("pages/trust.rs")),
    ("pages/usage.rs", include_str!("pages/usage.rs")),
    ("pages/usage_activity.rs", include_str!("pages/usage_activity.rs")),
    ("pages/dev_status.rs", include_str!("pages/dev_status.rs")),
    ("nav.rs", include_str!("nav.rs")),
    ("../../inser-agents/src/settings/flags.rs", include_str!("../../inser-agents/src/settings/flags.rs")),
    ("../../inser-agents/src/settings/follow.rs", include_str!("../../inser-agents/src/settings/follow.rs")),
    ("../../inser-agents/src/settings/page_models.rs", include_str!("../../inser-agents/src/settings/page_models.rs")),
    ("../../inser-agents/src/settings/providers.rs", include_str!("../../inser-agents/src/settings/providers.rs")),
    ("../../inser-agents/src/settings/setup.rs", include_str!("../../inser-agents/src/settings/setup.rs")),
    ("../../inser-agents/src/settings/trust.rs", include_str!("../../inser-agents/src/settings/trust.rs")),
    ("../../inser-agents/src/settings/mcp.rs", include_str!("../../inser-agents/src/settings/mcp.rs")),
    ("../../inser-agents/src/harness/update.rs", include_str!("../../inser-agents/src/harness/update.rs")),
    ("../../inser-agents-shell/src/harness_update.rs", include_str!("../../inser-agents-shell/src/harness_update.rs")),
    ("../../inser-core/src/harness/mod.rs", include_str!("../../inser-core/src/harness/mod.rs")),
    ("../../inser-core/src/harness/package.rs", include_str!("../../inser-core/src/harness/package.rs")),
];

/// Les mentions voulues : variable d'environnement d'un daemon RPC 2, ancienne clé MCP lue
/// telle quelle, nom rendu par le protocole (`harness_name` ne rend termorcharness que pour un
/// daemon RPC 2 ou muet), identifiants et fichier historiques, et l'avertissement de profils
/// distincts pour qui revient au paquet historique.
const ALLOWED: &[&str] = &[
    "TERMORCHARNESS_FLAGS",
    "termorcharness.network",
    "{ \"orcharness\" } else { \"termorcharness\" }",
    "{ \"orcharness/\" } else { \"termorcharness/\" }",
    "Afterwards::TermorcharnessCopy",
    "ProgramSource::Termorcharness",
    "Owner::Termorcharness",
    "\"termorcharnessd.log\"",
    "\"Kernel and termorcharness use separate profiles.",
    "\"Le Kernel et termorcharness ont des profils distincts.",
    "TERMORCHARNESS_DATA",
    "makescape/termorcharness-releases",
    "\"termorcharness-catalog.json\"",
    "\"termorcharness-catalog-latest.json\"",
    "CATALOG_ID: &str = \"termorcharness\"",
    "Family::Legacy => \"termorcharness\"",
    "whether it used termorcharness or the Orcharness Kernel",
    "si c'était termorcharness ou le Kernel Orcharness",
    // Fenêtre de reprise d'un profil historique (`harness_diagnostic/profile.rs`), montrée
    // seulement quand un profil termorcharness est détecté (`recovery::Offer`).
    "\"Keep your termorcharness sessions\"",
    "\"Retrouve tes sessions termorcharness\"",
    "\"Close termorcharness first.",
    "\"Ferme d'abord termorcharness.",
];

/// Les lignes de code (hors commentaires et hors tests) qui nomment encore termorcharness.
fn visible_mentions(source: &str) -> Vec<String> {
    // Coupe au premier module de tests, pas à un simple `use` ou `fn` réservé aux tests.
    let lines: Vec<&str> = source.lines().collect();
    let end = lines
        .windows(2)
        .position(|w| w[0].trim() == "#[cfg(test)]" && ["mod ", "pub mod ", "pub(crate) mod "].iter().any(|m| w[1].trim_start().starts_with(m)))
        .unwrap_or(lines.len());
    lines[..end]
        .iter()
        .map(|line| line.trim())
        .filter(|line| !line.starts_with("//"))
        .filter(|line| line.to_lowercase().contains("termorcharness"))
        .filter(|line| {
            let mut rest = (*line).to_owned();
            for allowed in ALLOWED {
                rest = rest.replace(allowed, "");
            }
            rest.to_lowercase().contains("termorcharness")
        })
        .map(str::to_owned)
        .collect()
}

#[test]
fn aucun_libelle_ne_nomme_termorcharness() {
    let found: Vec<String> = SOURCES
        .iter()
        .flat_map(|(path, source)| visible_mentions(source).into_iter().map(move |line| format!("{path}: {line}")))
        .collect();
    assert!(found.is_empty(), "libellés qui nomment encore termorcharness :\n{}", found.join("\n"));
}

/// Les dossiers et fichiers de libellés du harness, relus depuis le disque pour qu'un module
/// ajouté plus tard (sous-page, brique de réglages) soit couvert sans l'inscrire à la main.
const WALKED: &[&str] = &[
    "src/pages",
    "src/nav.rs",
    "src/screen.rs",
    "../inser-agents/src/settings",
    "../inser-agents/src/diagnostic.rs",
    "../inser-agents/src/harness/diagnostic.rs",
    "../inser-agents/src/harness/update.rs",
    "../inser-agents/src/sidebar.rs",
    "../inser-agents/src/session_list.rs",
    "../inser-agents/src/toasts.rs",
    "../inser-agents/src/review/copy.rs",
    "../inser-agents-ui/src",
    "../inser-agents-shell/src/delete_dialog.rs",
    "../inser-agents-shell/src/delete_sessions_dialog.rs",
    "../inser-agents-shell/src/session_menu.rs",
    "../inser-agents-shell/src/session_panes.rs",
    "../inser-agents-shell/src/harness_diagnostic.rs",
    "../inser-agents-shell/src/harness_diagnostic",
    "../inser-agents-shell/src/harness_update.rs",
    "../inser-core/src/harness/mod.rs",
    "../inser-core/src/harness/package.rs",
];

/// Un fichier qui ne contient que des tests ou des doublures : hors libellés.
fn test_only(path: &std::path::Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    name == "tests.rs" || name.ends_with("_tests.rs") || name.contains("fixture") || path.components().any(|c| c.as_os_str() == "tests")
}

fn walk(path: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    if path.is_dir() {
        let mut entries: Vec<_> = std::fs::read_dir(path).unwrap().map(|e| e.unwrap().path()).collect();
        entries.sort();
        for entry in entries {
            walk(&entry, out);
        }
    } else if path.extension().is_some_and(|e| e == "rs") && !test_only(path) {
        out.push(path.to_owned());
    }
}

#[test]
fn aucun_module_de_libelles_du_harness_ne_nomme_termorcharness() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for rel in WALKED {
        let path = root.join(rel);
        assert!(path.exists(), "chemin de libellés disparu : {rel}");
        walk(&path, &mut files);
    }
    // Garde-fou : le parcours voit bien les sous-modules, pas seulement les fichiers listés.
    assert!(files.len() > SOURCES.len(), "{} fichiers parcourus", files.len());
    let found: Vec<String> = files
        .iter()
        .flat_map(|path| {
            let source = std::fs::read_to_string(path).unwrap();
            let shown = path.strip_prefix(root).unwrap_or(path).display().to_string();
            visible_mentions(&source).into_iter().map(move |line| format!("{shown}: {line}"))
        })
        .collect();
    assert!(found.is_empty(), "libellés qui nomment encore termorcharness :\n{}", found.join("\n"));
}

#[test]
fn le_filtre_voit_un_libelle_et_garde_les_exceptions() {
    assert_eq!(visible_mentions("tr(\"termorcharness stops\", \"termorcharness arrête\")").len(), 1);
    assert!(visible_mentions("// termorcharness v0.2.2").is_empty());
    assert!(visible_mentions("tr(\"Set by TERMORCHARNESS_FLAGS\", \"Fixé par TERMORCHARNESS_FLAGS\")").is_empty());
    assert!(visible_mentions("fn f() {}\n#[cfg(test)]\nmod tests { assert_eq!(x, \"termorcharness 0.2.5\"); }").is_empty());
    assert_eq!(visible_mentions("#[cfg(test)]\nuse x;\nfn f() { tr(\"termorcharness stops\", \"\") }").len(), 1);
    // Le parcours saute les fichiers de tests et de doublures, pas les modules de libellés.
    use std::path::Path;
    assert!(test_only(Path::new("settings/mcp/auth_tests.rs")) && test_only(Path::new("schedules/triggers/tests.rs")));
    assert!(test_only(Path::new("settings/mcp/auth_fixture.rs")) && test_only(Path::new("x/tests/goals.rs")));
    assert!(!test_only(Path::new("harness_diagnostic/profile.rs")) && !test_only(Path::new("pages/schedules/triggers.rs")));
    // Une exception ne couvre que sa propre phrase : un autre libellé de la même ligne ressort.
    assert_eq!(visible_mentions("tr(\"Keep your termorcharness sessions\", \"Retrouve tes sessions termorcharness\") + tr(\"termorcharness stops\", \"\")").len(), 1);
}
