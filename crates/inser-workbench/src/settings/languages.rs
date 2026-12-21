//! Section « Langages » (features/settings/LanguagesSection.tsx) : logique pure. Les
//! serveurs de langage trouvés sur chaque machine du workspace, en lecture seule.

use inser_core::lsp::servers::FamilyDetection;
use inser_ui::workspace::{LOCAL_MACHINE, RemoteTag};

/// Familles connues, dans l'ordre d'affichage ; une clé inconnue garde son nom.
const FAMILIES: [(&str, &str); 15] = [
    ("rust", "Rust"),
    ("typescript", "TypeScript / JavaScript"),
    ("python", "Python"),
    ("go", "Go"),
    ("c", "C / C++"),
    ("json", "JSON"),
    ("css", "CSS"),
    ("html", "HTML"),
    ("yaml", "YAML"),
    ("toml", "TOML"),
    ("shell", "Shell"),
    ("markdown", "Markdown"),
    ("dockerfile", "Dockerfile"),
    ("lua", "Lua"),
    ("php", "PHP"),
];

pub fn family_label(key: &str) -> &str {
    FAMILIES.iter().find(|(k, _)| *k == key).map(|(_, l)| *l).unwrap_or(key)
}

/// Icônes Material d'une famille (deux quand elle couvre deux langages) ; `file` sinon.
pub fn family_icons(key: &str) -> &'static [&'static str] {
    match key {
        "rust" => &["rust"],
        "typescript" => &["typescript", "javascript"],
        "python" => &["python"],
        "go" => &["go"],
        "c" => &["c", "cpp"],
        "json" => &["json"],
        "css" => &["css"],
        "html" => &["html"],
        "yaml" => &["yaml"],
        "toml" => &["toml"],
        "shell" => &["console"],
        "markdown" => &["markdown"],
        "dockerfile" => &["docker"],
        "lua" => &["lua"],
        "php" => &["php"],
        _ => &["file"],
    }
}

/// Tri : familles connues dans leur ordre, puis les autres dans l'ordre reçu.
pub fn sort_detections(mut list: Vec<FamilyDetection>) -> Vec<FamilyDetection> {
    let rank = |key: &str| FAMILIES.iter().position(|(k, _)| *k == key).unwrap_or(FAMILIES.len());
    // Tri stable : à rang égal, l'ordre reçu.
    list.sort_by_key(|d| rank(&d.key));
    list
}

/// Machines distinctes des racines montées, dans l'ordre des racines ; la machine locale
/// seule si aucune racine n'est montée.
pub fn workspace_machines(folders: &[(String, Option<RemoteTag>)]) -> Vec<(String, Option<RemoteTag>)> {
    let mut out: Vec<(String, Option<RemoteTag>)> = Vec::new();
    for (machine, remote) in folders {
        if !out.iter().any(|(m, _)| m == machine) {
            out.push((machine.clone(), remote.clone()));
        }
    }
    if out.is_empty() {
        out.push((LOCAL_MACHINE.to_string(), None));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn det(key: &str) -> FamilyDetection {
        FamilyDetection { key: key.into(), found: None, searched: vec![] }
    }

    #[test]
    fn tri_familles_connues_puis_les_autres() {
        let sorted = sort_detections(vec![det("zig"), det("python"), det("elm"), det("rust")]);
        let keys: Vec<&str> = sorted.iter().map(|d| d.key.as_str()).collect();
        assert_eq!(keys, ["rust", "python", "zig", "elm"]);
        assert_eq!(family_label("c"), "C / C++");
        assert_eq!(family_label("zig"), "zig");
        assert_eq!(family_icons("c"), ["c", "cpp"]);
        assert_eq!(family_icons("zig"), ["file"]);
    }

    #[test]
    fn machines_distinctes_ou_locale() {
        let tag = RemoteTag { alias: "vps".into(), user: "u".into(), host: "h".into(), port: 22 };
        let m = workspace_machines(&[
            ("ssh:u@vps:22".into(), Some(tag.clone())),
            ("local".into(), None),
            ("ssh:u@vps:22".into(), Some(tag)),
        ]);
        assert_eq!(m.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["ssh:u@vps:22", "local"]);
        assert_eq!(workspace_machines(&[])[0].0, "local");
    }
}
