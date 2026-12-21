//! Fichiers pris en charge par un serveur de langage : famille de serveur
//! (même clé que la table d'inser-core, `lsp::servers::SERVERS`) et `languageId` LSP.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LspLanguage {
    pub key: &'static str,
    pub language_id: &'static str,
}

const fn l(key: &'static str, language_id: &'static str) -> LspLanguage {
    LspLanguage { key, language_id }
}

const BY_EXTENSION: &[(&str, LspLanguage)] = &[
    ("rs", l("rust", "rust")),
    ("ts", l("typescript", "typescript")),
    ("mts", l("typescript", "typescript")),
    ("cts", l("typescript", "typescript")),
    ("tsx", l("typescript", "typescriptreact")),
    ("js", l("typescript", "javascript")),
    ("mjs", l("typescript", "javascript")),
    ("cjs", l("typescript", "javascript")),
    ("jsx", l("typescript", "javascriptreact")),
    ("py", l("python", "python")),
    ("pyi", l("python", "python")),
    ("go", l("go", "go")),
    ("c", l("c", "c")),
    ("h", l("c", "c")),
    ("cc", l("c", "cpp")),
    ("cpp", l("c", "cpp")),
    ("cxx", l("c", "cpp")),
    ("hpp", l("c", "cpp")),
    ("hh", l("c", "cpp")),
    ("json", l("json", "json")),
    ("jsonc", l("json", "jsonc")),
    ("css", l("css", "css")),
    ("scss", l("css", "scss")),
    ("less", l("css", "less")),
    ("html", l("html", "html")),
    ("htm", l("html", "html")),
    ("yaml", l("yaml", "yaml")),
    ("yml", l("yaml", "yaml")),
    ("toml", l("toml", "toml")),
    ("sh", l("shell", "shellscript")),
    ("bash", l("shell", "shellscript")),
    ("zsh", l("shell", "shellscript")),
    ("md", l("markdown", "markdown")),
    ("markdown", l("markdown", "markdown")),
    ("dockerfile", l("dockerfile", "dockerfile")),
    ("lua", l("lua", "lua")),
    ("php", l("php", "php")),
];

/// Fichiers reconnus à leur nom complet (sans tenir compte de la casse).
const BY_NAME: &[(&str, LspLanguage)] = &[
    ("dockerfile", l("dockerfile", "dockerfile")),
    ("containerfile", l("dockerfile", "dockerfile")),
    (".bashrc", l("shell", "shellscript")),
    (".bash_profile", l("shell", "shellscript")),
    (".profile", l("shell", "shellscript")),
    (".zshrc", l("shell", "shellscript")),
];

pub fn lsp_language(path: &str) -> Option<LspLanguage> {
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
    let lower = name.to_lowercase();
    if let Some((_, lang)) = BY_NAME.iter().find(|(n, _)| *n == lower) {
        return Some(*lang);
    }
    let dot = lower.rfind('.')?;
    if dot == 0 {
        return None;
    }
    let ext = &lower[dot + 1..];
    BY_EXTENSION.iter().find(|(e, _)| *e == ext).map(|(_, lang)| *lang)
}

/// Programmes cherchés pour une famille, dans l'ordre de la table d'inser-core.
pub fn server_programs(key: &str) -> Vec<&'static str> {
    inser_core::lsp::servers::spec(key)
        .map(|s| s.candidates.iter().map(|c| c.program).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn par_extension_sans_tenir_compte_de_la_casse() {
        assert_eq!(lsp_language("/a/b/main.rs"), Some(l("rust", "rust")));
        assert_eq!(lsp_language("C:\\x\\App.TSX"), Some(l("typescript", "typescriptreact")));
        assert_eq!(lsp_language("ci.yml"), Some(l("yaml", "yaml")));
        assert_eq!(lsp_language("Cargo.toml"), Some(l("toml", "toml")));
        assert_eq!(lsp_language("run.sh"), Some(l("shell", "shellscript")));
        assert_eq!(lsp_language("a.zsh").map(|l| l.key), Some("shell"));
        assert_eq!(lsp_language("README.md"), Some(l("markdown", "markdown")));
        assert_eq!(lsp_language("init.lua").map(|l| l.key), Some("lua"));
        assert_eq!(lsp_language("index.php").map(|l| l.key), Some("php"));
        assert_eq!(lsp_language("web.dockerfile"), Some(l("dockerfile", "dockerfile")));
    }

    #[test]
    fn par_nom_complet() {
        assert_eq!(lsp_language("/srv/app/Dockerfile"), Some(l("dockerfile", "dockerfile")));
        assert_eq!(lsp_language("C:\\app\\dockerfile").map(|l| l.key), Some("dockerfile"));
        assert_eq!(lsp_language("Containerfile").map(|l| l.key), Some("dockerfile"));
        assert_eq!(lsp_language("/home/u/.bashrc"), Some(l("shell", "shellscript")));
        assert_eq!(lsp_language("/home/u/.zshrc").map(|l| l.key), Some("shell"));
    }

    #[test]
    fn inconnus_et_fichiers_caches_sans_extension() {
        assert_eq!(lsp_language("notes.txt"), None);
        assert_eq!(lsp_language("Makefile"), None);
        assert_eq!(lsp_language(".gitignore"), None);
        assert_eq!(lsp_language("Dockerfile.bak"), None);
    }

    /// Chaque famille reconnue a son serveur dans la table d'inser-core, et inversement.
    #[test]
    fn familles_suivent_la_table_d_inser_core() {
        let table = inser_core::lsp::servers::SERVERS;
        assert!(table.len() >= 15);
        for (_, lang) in BY_EXTENSION.iter().chain(BY_NAME) {
            assert!(inser_core::lsp::servers::spec(lang.key).is_some(), "{}", lang.key);
        }
        for spec in table {
            assert!(BY_EXTENSION.iter().any(|(_, l)| l.key == spec.key), "{}", spec.key);
        }
        assert_eq!(server_programs("python"), vec!["pyright-langserver", "pylsp"]);
        assert_eq!(server_programs("rust"), vec!["rust-analyzer"]);
        assert!(server_programs("nope").is_empty());
    }
}
