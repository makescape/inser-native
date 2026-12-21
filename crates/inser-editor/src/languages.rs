//! Langage d'un fichier (editor/languages.ts) : nom affiché dans la barre d'état et
//! grammaire tree-sitter de l'éditeur (gpui-component). Le nom exact d'abord (Makefile),
//! puis l'extension : `Makefile.md` reste du Markdown.

use inser_core::i18n::tr;

use crate::paths::base_name;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Language {
    /// Nom affiché (barre d'état), comme l'original.
    pub name: &'static str,
    /// Nom de la grammaire tree-sitter de gpui-component.
    pub grammar: &'static str,
}

const fn lang(name: &'static str, grammar: &'static str) -> Language {
    Language { name, grammar }
}

const MAKEFILE: Language = lang("Makefile", "make");

fn by_extension(ext: &str) -> Option<Language> {
    Some(match ext {
        "js" | "mjs" | "cjs" => lang("JavaScript", "javascript"),
        "jsx" => lang("JavaScript JSX", "javascript"),
        "ts" => lang("TypeScript", "typescript"),
        "tsx" => lang("TypeScript JSX", "tsx"),
        "rs" => lang("Rust", "rust"),
        "json" => lang("JSON", "json"),
        "html" | "htm" => lang("HTML", "html"),
        "css" => lang("CSS", "css"),
        "md" | "markdown" => lang("Markdown", "markdown"),
        "py" => lang("Python", "python"),
        "mk" => MAKEFILE,
        _ => return None,
    })
}

fn extension_of(path: &str) -> String {
    let base = file_name(path);
    match base.rfind('.') {
        Some(dot) => base[dot + 1..].to_lowercase(),
        None => String::new(),
    }
}

/// Nom du fichier seul (après le dernier séparateur, même vide).
fn file_name(path: &str) -> &str {
    path.rfind(['/', '\\']).map(|i| &path[i + 1..]).unwrap_or(path)
}

pub fn lookup(path: &str) -> Option<Language> {
    let base = file_name(path);
    if matches!(base, "GNUmakefile" | "Makefile" | "makefile") {
        return Some(MAKEFILE);
    }
    if let Some(l) = by_extension(&extension_of(path)) {
        return Some(l);
    }
    (base.starts_with("Makefile.") || base.starts_with("makefile.")).then_some(MAKEFILE)
}

/// Nom du langage (barre d'état), « Texte brut » à défaut.
pub fn language_name(path: &str) -> &'static str {
    lookup(path).map(|l| l.name).unwrap_or(tr("Plain text", "Texte brut"))
}

/// Grammaire de l'éditeur, `text` à défaut.
pub fn grammar_of(path: &str) -> &'static str {
    lookup(path).map(|l| l.grammar).unwrap_or("text")
}

pub fn is_markdown(path: &str) -> bool {
    matches!(extension_of(path).as_str(), "md" | "markdown")
}

/// Grammaire d'un bloc de code Markdown, d'après son nom de langage.
pub fn code_grammar(name: &str) -> Option<&'static str> {
    Some(match name.to_lowercase().as_str() {
        "js" | "javascript" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "typescript" => "typescript",
        "tsx" => "tsx",
        "rs" | "rust" => "rust",
        "json" => "json",
        "html" | "htm" => "html",
        "css" => "css",
        "py" | "python" => "python",
        "make" | "makefile" | "mk" => "make",
        _ => return None,
    })
}

/// Le dernier segment d'un chemin, pour l'affichage.
pub fn display_name(path: &str) -> &str {
    base_name(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makefile_reconnu_par_son_nom() {
        for path in [
            "Makefile",
            "makefile",
            "GNUmakefile",
            "/home/kev/projet/Makefile",
            "C:\\projet\\sous.dossier\\makefile",
            "/srv/Makefile.am",
            "Makefile.linux",
            "regles.mk",
            "/a/b/COMMUN.MK",
        ] {
            assert_eq!(language_name(path), "Makefile", "{path}");
        }
        assert_eq!(grammar_of("Makefile"), "make");
    }

    #[test]
    fn extension_connue_l_emporte() {
        assert_eq!(language_name("Makefile.md"), "Markdown");
        assert_eq!(language_name("/docs/Makefile.json"), "JSON");
    }

    #[test]
    fn noms_proches() {
        assert_eq!(language_name("Makefiles"), "Plain text");
        assert_eq!(language_name("mon-makefile"), "Plain text");
        assert_eq!(language_name("Makefile/README"), "Plain text");
        assert_eq!(language_name("/dossier.mk/notes"), "Plain text");
    }

    #[test]
    fn extension_du_nom_seul() {
        assert_eq!(language_name("/projet.v2/src/main.ts"), "TypeScript");
        assert_eq!(language_name("C:\\a.b\\LISEZMOI"), "Plain text");
        assert_eq!(language_name("x.constructor"), "Plain text");
        assert_eq!(grammar_of("x.toString"), "text");
    }

    #[test]
    fn markdown() {
        assert_eq!(language_name("README.markdown"), "Markdown");
        assert!(is_markdown("/docs/spec.md"));
        assert!(is_markdown("C:\\docs\\NOTES.MARKDOWN"));
        assert!(is_markdown("Makefile.md"));
        assert!(!is_markdown("Makefile"));
        assert!(!is_markdown("/a.md/b.txt"));
    }

    #[test]
    fn blocs_de_code() {
        for name in ["js", "javascript", "mjs", "cjs", "jsx", "ts", "typescript", "tsx", "rs", "rust", "json", "html", "htm", "css", "py", "python", "make", "makefile", "mk"] {
            assert!(code_grammar(name).is_some(), "{name}");
        }
        assert_eq!(code_grammar("TS"), code_grammar("typescript"));
        assert_eq!(code_grammar("Makefile"), Some("make"));
        assert_eq!(code_grammar(""), None);
        assert_eq!(code_grammar("cobol"), None);
        assert_eq!(code_grammar("constructor"), None);
    }
}
