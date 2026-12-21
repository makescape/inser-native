//! Complétion de chemin du sélecteur de dossier distant (features/remote/pathComplete.ts), à
//! la manière d'un shell : le champ se lit « dossier/ + préfixe », le dossier est listé et ses
//! sous-dossiers sont filtrés par le préfixe. Chemins POSIX uniquement (`/`).

/// Sous-dossier proposé : nom affiché et chemin absolu renvoyé par le backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub name: String,
    pub path: String,
}

/// Saisie découpée : `dir_raw` tel que tapé (`~/src/`), `dir` résolu et normalisé, `prefix`
/// le dernier segment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitInput {
    pub dir_raw: String,
    pub dir: String,
    pub prefix: String,
}

/// Lecteur d'un chemin de serveur Windows (`C:/…`, OpenSSH pour Windows), sinon `None`.
fn drive(path: &str) -> Option<&str> {
    let b = path.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'/')).then(|| &path[..2])
}

/// Chemin absolu sans `.`, `..`, `//` ni `/` final (sauf la racine). Un lecteur (`C:`) en
/// tête est gardé.
pub fn normalize_path(path: &str) -> String {
    if let Some(d) = drive(path) {
        return format!("{d}{}", normalize_path(&path[2..]));
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    format!("/{}", parts.join("/"))
}

/// `dir/name` sans doubler le `/` (comme le backend).
pub fn join_path(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

/// Chemin terminé par `/` : le champ liste alors le dossier lui-même.
pub fn with_slash(path: &str) -> String {
    if path.ends_with('/') { path.to_string() } else { format!("{path}/") }
}

/// Résout un dossier saisi : `~` vaut le dossier personnel, un chemin relatif part de lui aussi.
pub fn resolve_dir(dir_raw: &str, home: &str) -> String {
    if dir_raw == "~" || dir_raw.starts_with("~/") {
        normalize_path(&format!("{home}/{}", &dir_raw[1..]))
    } else if dir_raw.starts_with('/') || drive(dir_raw).is_some() {
        normalize_path(dir_raw)
    } else {
        normalize_path(&format!("{home}/{dir_raw}"))
    }
}

/// Découpe la saisie en dossier + préfixe du nom ; `~` seul se lit `~/`.
pub fn split_input(input: &str, home: &str) -> SplitInput {
    let text = if input == "~" { "~/" } else { input };
    let cut = text.rfind('/').map(|i| i + 1).unwrap_or(0);
    let dir_raw = &text[..cut];
    SplitInput { dir_raw: dir_raw.to_string(), dir: resolve_dir(dir_raw, home), prefix: text[cut..].to_string() }
}

/// Sous-dossiers qui commencent par `prefix` : d'abord ceux dont la casse correspond, puis
/// les autres (casse ignorée), dans l'ordre de la liste.
pub fn filter_matches(entries: &[Candidate], prefix: &str) -> Vec<Candidate> {
    if prefix.is_empty() {
        return entries.to_vec();
    }
    let lower = prefix.to_lowercase();
    let mut exact = Vec::new();
    let mut other = Vec::new();
    for entry in entries {
        if entry.name.starts_with(prefix) {
            exact.push(entry.clone());
        } else if entry.name.to_lowercase().starts_with(&lower) {
            other.push(entry.clone());
        }
    }
    exact.extend(other);
    exact
}

/// Candidats à la complétion : sans les dossiers cachés, sauf si le préfixe commence par `.`.
pub fn completion_candidates(matches: &[Candidate], prefix: &str) -> Vec<Candidate> {
    if prefix.starts_with('.') {
        matches.to_vec()
    } else {
        matches.iter().filter(|m| !m.name.starts_with('.')).cloned().collect()
    }
}

/// Plus long préfixe commun (casse ignorée), écrit comme le premier nom.
pub fn common_prefix(names: &[&str]) -> String {
    let Some(first) = names.first() else {
        return String::new();
    };
    let chars: Vec<char> = first.chars().collect();
    let mut length = chars.len();
    for name in &names[1..] {
        let other: Vec<char> = name.chars().collect();
        let mut i = 0;
        while i < length && i < other.len() && chars[i].to_lowercase().eq(other[i].to_lowercase()) {
            i += 1;
        }
        length = i;
    }
    chars[..length].iter().collect()
}

/// Texte fantôme après la saisie : la fin du nom proposé, puis `/`.
pub fn ghost_text(prefix: &str, name: &str) -> String {
    if !name.to_lowercase().starts_with(&prefix.to_lowercase()) {
        return String::new();
    }
    let rest: String = name.chars().skip(prefix.chars().count()).collect();
    format!("{rest}/")
}

/// Complétion à appliquer : le nouveau dernier segment, et s'il désigne un dossier complet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    pub text: String,
    pub path: Option<String>,
}

/// Ce que fait Tab : l'élément surligné s'il y en a un ; sinon le seul candidat ; sinon le
/// préfixe commun s'il allonge la saisie ; sinon le premier candidat (si un préfixe a été
/// tapé). `None` : Tab garde son rôle.
pub fn tab_completion(prefix: &str, candidates: &[Candidate], highlighted: Option<&Candidate>) -> Option<Completion> {
    if let Some(h) = highlighted {
        return Some(Completion { text: h.name.clone(), path: Some(h.path.clone()) });
    }
    match candidates {
        [] => None,
        [only] => Some(Completion { text: only.name.clone(), path: Some(only.path.clone()) }),
        _ => {
            let names: Vec<&str> = candidates.iter().map(|c| c.name.as_str()).collect();
            let common = common_prefix(&names);
            // Même s'il forme un nom entier (« lab » pour « lab », « lab2 »), on s'arrête là, sans `/`.
            if common.chars().count() > prefix.chars().count() {
                Some(Completion { text: common, path: None })
            } else if !prefix.is_empty() {
                Some(Completion { text: candidates[0].name.clone(), path: Some(candidates[0].path.clone()) })
            } else {
                None
            }
        }
    }
}

/// Dossier parent (lib/paths.ts `parentPath`).
pub fn parent_path(path: &str) -> String {
    match path.rfind(['\\', '/']) {
        None => path.to_string(),
        Some(0) => path[..1].to_string(),
        Some(cut) => path[..cut].to_string(),
    }
}

/// Dernier segment d'un chemin (lib/paths.ts `baseName`).
pub fn base_name(path: &str) -> String {
    path.split(['\\', '/']).rfind(|s| !s.is_empty()).unwrap_or(path).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/home/kev";

    fn dir(name: &str) -> Candidate {
        Candidate { name: name.into(), path: join_path(HOME, name) }
    }

    fn names(list: &[Candidate]) -> Vec<&str> {
        list.iter().map(|c| c.name.as_str()).collect()
    }

    fn split(dir_raw: &str, dir: &str, prefix: &str) -> SplitInput {
        SplitInput { dir_raw: dir_raw.into(), dir: dir.into(), prefix: prefix.into() }
    }

    #[test]
    fn normalisation_des_chemins() {
        assert_eq!(normalize_path("/"), "/");
        assert_eq!(normalize_path("/home/kev/"), "/home/kev");
        assert_eq!(normalize_path("//home//kev/./lab/../src"), "/home/kev/src");
        assert_eq!(normalize_path("/.."), "/");
        assert_eq!(join_path("/", "etc"), "/etc");
        assert_eq!(join_path("/home", "kev"), "/home/kev");
        assert_eq!(with_slash("/home"), "/home/");
        assert_eq!(with_slash("/"), "/");
    }

    #[test]
    fn resolution_du_dossier_saisi() {
        assert_eq!(resolve_dir("", HOME), HOME);
        assert_eq!(resolve_dir("/", HOME), "/");
        assert_eq!(resolve_dir("~", HOME), HOME);
        assert_eq!(resolve_dir("~/lab/", HOME), "/home/kev/lab");
        assert_eq!(resolve_dir("lab/", HOME), "/home/kev/lab");
        assert_eq!(resolve_dir("/var/log/", HOME), "/var/log");
    }

    #[test]
    fn decoupe_dossier_et_prefixe() {
        assert_eq!(split_input("/home/kev/lab", HOME), split("/home/kev/", HOME, "lab"));
        assert_eq!(split_input("/home/kev/", HOME), split("/home/kev/", HOME, ""));
        assert_eq!(split_input("/", HOME), split("/", "/", ""));
        assert_eq!(split_input("/ho", HOME), split("/", "/", "ho"));
        assert_eq!(split_input("~", HOME), split("~/", HOME, ""));
        assert_eq!(split_input("~/la", HOME), split("~/", HOME, "la"));
        assert_eq!(split_input("lab", HOME), split("", HOME, "lab"));
        assert_eq!(split_input("", HOME), split("", HOME, ""));
    }

    #[test]
    fn filtrage_par_prefixe_casse_exacte_d_abord() {
        let entries = vec![dir(".cache"), dir(".local"), dir("Lab"), dir("lab"), dir("labo"), dir("src")];
        assert_eq!(names(&filter_matches(&entries, "")), names(&entries));
        assert_eq!(names(&filter_matches(&entries, "la")), vec!["lab", "labo", "Lab"]);
        assert_eq!(names(&filter_matches(&entries, "LA")), vec!["Lab", "lab", "labo"]);
        assert_eq!(names(&filter_matches(&entries, ".")), vec![".cache", ".local"]);
        assert!(filter_matches(&entries, "xyz").is_empty());
    }

    #[test]
    fn dossiers_caches_exclus_sauf_prefixe_en_point() {
        let entries = vec![dir(".cache"), dir("lab")];
        assert_eq!(names(&completion_candidates(&entries, "")), vec!["lab"]);
        assert_eq!(names(&completion_candidates(&entries, ".")), vec![".cache", "lab"]);
    }

    #[test]
    fn prefixe_commun_et_texte_fantome() {
        assert_eq!(common_prefix(&[]), "");
        assert_eq!(common_prefix(&["laboratoire"]), "laboratoire");
        assert_eq!(common_prefix(&["labo", "laboratoire", "Labs"]), "lab");
        assert_eq!(common_prefix(&["src", "lab"]), "");
        assert_eq!(ghost_text("la", "labo"), "bo/");
        assert_eq!(ghost_text("LA", "labo"), "bo/");
        assert_eq!(ghost_text("lab", "lab"), "/");
        assert_eq!(ghost_text("x", "lab"), "");
    }

    #[test]
    fn tab_surligne_unique_prefixe_commun_puis_premier() {
        let lab = dir("lab");
        let lab2 = dir("lab2");
        let labo = dir("laboratoire");
        let c = |text: &str, path: Option<&str>| Some(Completion { text: text.into(), path: path.map(Into::into) });
        assert_eq!(tab_completion("l", &[lab.clone(), labo.clone()], None), c("lab", None));
        assert_eq!(tab_completion("lab", &[lab.clone(), lab2], None), c("lab", Some(&lab.path)));
        assert_eq!(tab_completion("lab", std::slice::from_ref(&labo), None), c("laboratoire", Some(&labo.path)));
        assert_eq!(tab_completion("l", &[lab.clone(), labo.clone()], Some(&labo)), c("laboratoire", Some(&labo.path)));
        assert_eq!(tab_completion("", &[lab.clone(), dir("src")], None), None);
        assert_eq!(tab_completion("", std::slice::from_ref(&lab), None), c("lab", Some(&lab.path)));
        assert_eq!(tab_completion("x", &[], None), None);
    }

    #[test]
    fn serveur_windows_chemins_a_lecteur() {
        assert_eq!(normalize_path("C:/Users/kev/"), "C:/Users/kev");
        assert_eq!(normalize_path("C:/"), "C:/");
        assert_eq!(resolve_dir("C:/Users/", "C:/Users/kev"), "C:/Users");
        assert_eq!(split_input("C:/Users/ke", "C:/Users/kev"), split("C:/Users/", "C:/Users", "ke"));
        assert_eq!(resolve_dir("~/lab/", "C:/Users/kev"), "C:/Users/kev/lab");
    }

    #[test]
    fn parent_et_nom() {
        assert_eq!(parent_path("/home/kev"), "/home");
        assert_eq!(parent_path("/home"), "/");
        assert_eq!(parent_path("/"), "/");
        assert_eq!(base_name("/home/kev/"), "kev");
        assert_eq!(base_name("/"), "/");
    }
}
