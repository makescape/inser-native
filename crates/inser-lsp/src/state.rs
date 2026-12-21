//! État affiché du LSP (lsp/store.ts) : serveurs, problèmes par fichier, références,
//! message bref de la barre d'état. Logique pure : `LspStore` l'enveloppe.

use std::collections::BTreeMap;

use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;
use inser_ui::workspace::FileKey;

/// État du serveur d'une famille de langages, pour la barre d'état.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerStatus {
    Starting,
    Ready { name: String },
    Restarting { name: String, message: String },
    Missing { programs: Vec<String> },
    Failed { name: String, message: String },
}

/// Gravité LSP : 1 erreur, 2 avertissement, 3 information, 4 suggestion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Error = 1,
    Warning = 2,
    Info = 3,
    Hint = 4,
}

impl Severity {
    pub fn from_lsp(value: Option<u64>) -> Self {
        match value {
            Some(2) => Self::Warning,
            Some(3) => Self::Info,
            Some(4) => Self::Hint,
            _ => Self::Error,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Error => tr("Error", "Erreur"),
            Self::Warning => tr("Warning", "Avertissement"),
            Self::Info => "Information",
            Self::Hint => tr("Hint", "Suggestion"),
        }
    }
}

/// Diagnostic tel qu'affiché dans « Problèmes » : lignes et colonnes à partir de 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub severity: Severity,
    pub message: String,
    pub source: Option<String>,
    pub code: Option<String>,
    pub line: u32,
    pub col: u32,
    pub end_line: u32,
    pub end_col: u32,
}

/// Diagnostics d'un fichier ; `path` est son chemin sur sa machine (affichage), `key` le
/// serveur qui les a publiés.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileProblems {
    pub file: FileKey,
    pub path: String,
    pub key: String,
    pub problems: Vec<Problem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReferenceItem {
    pub file: FileKey,
    /// Chemin du fichier sur sa machine (affichage, tri).
    pub path: String,
    pub line: u32,
    pub col: u32,
    pub end_col: u32,
    /// Ligne de code, une fois lue.
    pub preview: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReferenceList {
    pub title: String,
    pub items: Vec<ReferenceItem>,
    pub loading: bool,
}

#[derive(Default, Debug)]
pub struct LspState {
    pub servers: BTreeMap<String, ServerStatus>,
    /// Diagnostics publiés, par fichier.
    pub problems: BTreeMap<FileKey, FileProblems>,
    pub errors: usize,
    pub warnings: usize,
    pub references: Option<ReferenceList>,
    /// Message bref de la barre d'état (« Aucune définition trouvée »…).
    pub notice: Option<String>,
    /// Erreur d'un serveur (`window/showMessage` de type erreur) : affichée jusqu'à ce
    /// qu'on la ferme, comme le bandeau d'erreur de l'app d'origine (`showError`).
    pub error: Option<String>,
}

impl LspState {
    pub fn set_server(&mut self, key: &str, status: Option<ServerStatus>) {
        match status {
            Some(s) => {
                self.servers.insert(key.to_string(), s);
            }
            None => {
                self.servers.remove(key);
            }
        }
    }

    fn recount(&mut self) {
        let (mut errors, mut warnings) = (0, 0);
        for p in self.problems.values().flat_map(|f| &f.problems) {
            match p.severity {
                Severity::Error => errors += 1,
                Severity::Warning => warnings += 1,
                _ => {}
            }
        }
        self.errors = errors;
        self.warnings = warnings;
    }

    /// Remplace les problèmes d'un fichier ; faux si rien n'a changé (même publication
    /// qu'avant, fréquente pendant la frappe : pas de rendu).
    pub fn set_problems(&mut self, file: &FileKey, key: &str, list: Vec<Problem>) -> bool {
        match self.problems.get(file) {
            None if list.is_empty() => return false,
            Some(current) if current.key == key && current.problems == list => return false,
            _ => {}
        }
        if list.is_empty() {
            self.problems.remove(file);
        } else {
            self.problems.insert(
                file.clone(),
                FileProblems { file: file.clone(), path: file.path.clone(), key: key.to_string(), problems: list },
            );
        }
        self.recount();
        true
    }

    /// Efface les diagnostics d'un serveur (arrêté), ou tous.
    pub fn clear_problems(&mut self, key: Option<&str>) {
        match key {
            Some(key) => self.problems.retain(|_, f| f.key != key),
            None => self.problems.clear(),
        }
        self.recount();
    }

    /// Lignes de code lues pour les références d'un fichier.
    pub fn set_preview(&mut self, file: &FileKey, lines: &BTreeMap<u32, String>) {
        let Some(references) = self.references.as_mut() else { return };
        for item in references.items.iter_mut().filter(|i| &i.file == file) {
            if let Some(line) = lines.get(&item.line) {
                item.preview = Some(line.clone());
            }
        }
    }

    pub fn reset(&mut self) {
        self.servers.clear();
        self.problems.clear();
        self.errors = 0;
        self.warnings = 0;
        self.references = None;
        self.error = None;
    }

    /// Fichiers à problèmes, triés par chemin.
    pub fn sorted_files(&self) -> Vec<&FileProblems> {
        let mut files: Vec<&FileProblems> = self.problems.values().collect();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        files
    }
}

/// Ordre des problèmes d'un fichier : position, puis gravité.
pub fn sort_problems(list: &mut [Problem]) {
    list.sort_by(|a, b| a.line.cmp(&b.line).then(a.col.cmp(&b.col)).then(a.severity.cmp(&b.severity)));
}

/// « 2 erreurs, 1 avertissement ».
pub fn counts_label(errors: usize, warnings: usize) -> String {
    let suffix = |n| if n > 1 || (n == 0 && !is_fr()) { "s" } else { "" };
    tr_format!(
        "{errors} error{}, {warnings} warning{}",
        "{errors} erreur{}, {warnings} avertissement{}",
        suffix(errors),
        suffix(warnings)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn problem(severity: Severity, line: u32) -> Problem {
        Problem {
            severity,
            message: "m".into(),
            source: None,
            code: None,
            line,
            col: 1,
            end_line: line,
            end_col: 2,
        }
    }

    #[test]
    fn compteurs_et_publications_identiques() {
        let mut s = LspState::default();
        let a = FileKey::local("C:\\a.rs");
        assert!(!s.set_problems(&a, "rust@1", vec![]));
        assert!(s.set_problems(&a, "rust@1", vec![problem(Severity::Error, 1), problem(Severity::Warning, 2)]));
        assert_eq!((s.errors, s.warnings), (1, 1));
        // Même publication : rien ne change.
        assert!(!s.set_problems(&a, "rust@1", vec![problem(Severity::Error, 1), problem(Severity::Warning, 2)]));
        let b = FileKey::local("C:\\b.ts");
        s.set_problems(&b, "typescript@1", vec![problem(Severity::Error, 3), problem(Severity::Hint, 4)]);
        assert_eq!((s.errors, s.warnings), (2, 1));
        // Serveur arrêté : ses problèmes disparaissent.
        s.clear_problems(Some("rust@1"));
        assert_eq!((s.errors, s.warnings), (1, 0));
        assert!(s.set_problems(&b, "typescript@1", vec![]));
        assert!(s.problems.is_empty());
        assert_eq!((s.errors, s.warnings), (0, 0));
    }

    #[test]
    fn apercus_des_references() {
        let mut s = LspState::default();
        let a = FileKey::local("/a.rs");
        let item = |line| ReferenceItem { file: a.clone(), path: "/a.rs".into(), line, col: 1, end_col: 2, preview: None };
        s.references = Some(ReferenceList { title: "Références".into(), items: vec![item(1), item(3)], loading: true });
        s.set_preview(&a, &BTreeMap::from([(3, "let x = 1;".to_string())]));
        let refs = s.references.as_ref().unwrap();
        assert_eq!(refs.items[0].preview, None);
        assert_eq!(refs.items[1].preview.as_deref(), Some("let x = 1;"));
    }

    #[test]
    fn tri_et_libelles() {
        use inser_core::i18n::{Language, with_language};
        let mut list = vec![problem(Severity::Warning, 2), problem(Severity::Error, 2), problem(Severity::Hint, 1)];
        sort_problems(&mut list);
        assert_eq!(list.iter().map(|p| p.severity).collect::<Vec<_>>(), vec![Severity::Hint, Severity::Error, Severity::Warning]);
        assert_eq!(counts_label(1, 0), "1 error, 0 warnings");
        assert_eq!(counts_label(2, 3), "2 errors, 3 warnings");
        let levels = [Severity::Error, Severity::Warning, Severity::Info, Severity::Hint];
        assert_eq!(levels.map(Severity::label), ["Error", "Warning", "Information", "Hint"]);
        with_language(Language::French, || {
            assert_eq!(counts_label(1, 0), "1 erreur, 0 avertissement");
            assert_eq!(counts_label(2, 3), "2 erreurs, 3 avertissements");
            assert_eq!(levels.map(Severity::label), ["Erreur", "Avertissement", "Information", "Suggestion"]);
        });
        assert_eq!(Severity::from_lsp(None), Severity::Error);
        assert_eq!(Severity::from_lsp(Some(4)), Severity::Hint);
    }
}
