//! Entrées de l'écran d'accueil (shell/recents.ts) et suffixes des onglets de même nom
//! (shell/tabLabels.ts), fichier `.inser-workspace` (stores/workspaceFile.ts). Modules purs.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{Datelike, Local, TimeZone};
use inser_core::i18n::{is_fr, tr};
use inser_core::store::{FolderRow, FolderSpec, WorkspaceSummary};
use inser_core::tr_format;

use crate::paths::{base_name, parent_path};

/// Une entrée de l'écran d'accueil, prête à afficher.
#[derive(Clone, Debug, PartialEq)]
pub struct RecentItem {
    pub id: i64,
    pub title: String,
    /// « SSH : hôte » pour un workspace distant.
    pub tag: Option<String>,
    /// Texte court de droite (dossier parent ou chemins).
    pub location: String,
    /// Chemins complets (info-bulle).
    pub detail: String,
    pub last_opened: i64,
    /// Le workspace ouvert : marqué « ouvert », sans suppression.
    pub current: bool,
}

/// Libellé d'un hôte SSH : l'alias, sinon `utilisateur@hôte`.
fn host_label(alias: &str, user: &str, host: &str) -> String {
    if alias.contains('@') || alias == host { format!("{user}@{host}") } else { alias.to_string() }
}

fn ordered(folders: &[FolderRow]) -> Vec<&FolderRow> {
    let mut f: Vec<&FolderRow> = folders.iter().collect();
    f.sort_by_key(|f| f.position);
    f
}

fn ssh_host(f: &FolderRow) -> Option<String> {
    match &f.spec {
        FolderSpec::Ssh { alias, user, host, .. } => Some(host_label(alias, user, host)),
        FolderSpec::Local { .. } => None,
    }
}

/// Hôtes distincts des dossiers distants, dans l'ordre des dossiers.
fn hosts_of(folders: &[FolderRow]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for h in ordered(folders).into_iter().filter_map(ssh_host) {
        if !out.contains(&h) {
            out.push(h);
        }
    }
    out
}

/// Titre d'un workspace récent : son nom, sinon ses dossiers (« api, inser »).
pub fn recent_title(name: Option<&str>, folders: &[FolderRow]) -> String {
    if let Some(n) = name.map(str::trim).filter(|n| !n.is_empty()) {
        return n.to_string();
    }
    let labels: Vec<String> = ordered(folders)
        .iter()
        .map(|f| {
            let p = f.spec.path();
            let b = base_name(p);
            if b.is_empty() { p.to_string() } else { b.to_string() }
        })
        .collect();
    if labels.is_empty() { tr("Empty workspace", "Workspace vide").into() } else { labels.join(", ") }
}

/// Chemins des dossiers, préfixés de l'hôte s'ils sont distants.
pub fn recent_detail(folders: &[FolderRow]) -> String {
    ordered(folders)
        .iter()
        .map(|f| match ssh_host(f) {
            Some(h) => format!("{h}:{}", f.spec.path()),
            None => f.spec.path().to_string(),
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// « SSH : hôte », « SSH : 2 hôtes », ou rien si tout est local.
pub fn recent_tag(folders: &[FolderRow]) -> Option<String> {
    let hosts = hosts_of(folders);
    match hosts.len() {
        0 => None,
        1 => Some(tr_format!("SSH: {}", "SSH : {}", hosts[0])),
        n => Some(tr_format!("SSH: {n} hosts", "SSH : {n} hôtes")),
    }
}

/// Dossier parent, séparateurs de fin ignorés ; une racine est son propre parent.
pub fn parent_folder(path: &str) -> String {
    let mut trimmed = path;
    while trimmed.len() > 1 && (trimmed.ends_with('\\') || trimmed.ends_with('/')) {
        trimmed = &trimmed[..trimmed.len() - 1];
    }
    let is_drive = |s: &str| s.len() == 2 && s.as_bytes()[0].is_ascii_alphabetic() && s.as_bytes()[1] == b':';
    if is_drive(trimmed) {
        return format!("{trimmed}\\");
    }
    let Some(cut) = trimmed.rfind(['\\', '/']) else { return trimmed.to_string() };
    let parent = &trimmed[..cut];
    if parent.is_empty() {
        return trimmed[..1].to_string();
    }
    if is_drive(parent) {
        return format!("{parent}{}", &trimmed[cut..cut + 1]);
    }
    parent.to_string()
}

/// Texte de droite d'un récent : le dossier parent d'un seul dossier, sinon les chemins ;
/// l'hôte n'est rappelé que si le workspace mêle plusieurs machines.
pub fn recent_location(folders: &[FolderRow]) -> String {
    let list = ordered(folders);
    let hosts = hosts_of(folders);
    let any_local = list.iter().any(|f| matches!(f.spec, FolderSpec::Local { .. }));
    let mixed = hosts.len() > 1 || (hosts.len() == 1 && any_local);
    let show = |f: &FolderRow, path: String| match ssh_host(f) {
        Some(h) if mixed => format!("{h}:{path}"),
        _ => path,
    };
    if list.len() == 1 {
        return show(list[0], parent_folder(list[0].spec.path()));
    }
    list.iter().map(|f| show(f, f.spec.path().to_string())).collect::<Vec<_>>().join(" · ")
}

/// Entrée d'accueil d'un workspace enregistré ; `current` : workspace ouvert.
pub fn recent_item(summary: &WorkspaceSummary, current: Option<i64>) -> RecentItem {
    let w = &summary.workspace;
    RecentItem {
        id: w.id,
        title: recent_title(w.name.as_deref(), &summary.folders),
        tag: recent_tag(&summary.folders),
        location: recent_location(&summary.folders),
        detail: recent_detail(&summary.folders),
        last_opened: w.last_opened,
        current: current == Some(w.id),
    }
}

/// Nombre de récents affichés avant « Tout voir ».
pub const RECENTS_SHOWN: usize = 5;

const MONTHS_FR: [&str; 12] =
    ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"];

/// Date relative sur sept jours, puis date locale avec l'année si elle diffère.
/// Les deux instants sont en millisecondes.
pub fn relative_date(time: i64, now: i64) -> String {
    let elapsed = (now - time).max(0);
    if elapsed < 60_000 {
        return tr("just now", "à l'instant").into();
    }
    if elapsed < 3_600_000 {
        let m = elapsed / 60_000;
        return tr_format!("{m} minute{} ago", "il y a {m} minute{}", if m > 1 { "s" } else { "" });
    }
    let (Some(t), Some(n)) = (Local.timestamp_millis_opt(time).single(), Local.timestamp_millis_opt(now).single()) else {
        return String::new();
    };
    // Jours calendaires : « hier » dès minuit passé.
    let days = (n.date_naive() - t.date_naive()).num_days();
    match days {
        0 => {
            let h = elapsed / 3_600_000;
            tr_format!("{h} hour{} ago", "il y a {h} heure{}", if h > 1 { "s" } else { "" })
        }
        1 => tr("yesterday", "hier").into(),
        2 => tr("2 days ago", "avant-hier").into(),
        d if d < 7 => tr_format!("{d} days ago", "il y a {d} jours"),
        _ if is_fr() => {
            let month = MONTHS_FR[t.month0() as usize];
            if t.year() == n.year() { format!("{} {month}", t.day()) } else { format!("{} {month} {}", t.day(), t.year()) }
        }
        _ => t.format(if t.year() == n.year() { "%B %-d" } else { "%B %-d, %Y" }).to_string(),
    }
}

// --- Suffixes des onglets de même nom ------------------------------------------------

/// Racine d'un onglet, telle que la barre d'onglets la nomme.
#[derive(Clone, Debug, PartialEq)]
pub struct TabFolder {
    pub id: i64,
    pub label: String,
    pub host: Option<String>,
}

#[derive(Clone, Debug)]
pub struct TabInfo<K> {
    pub key: K,
    /// Fichier montré (un diff et l'onglet de son fichier ont le même).
    pub file: String,
    pub name: String,
    pub path: String,
    pub folder: Option<TabFolder>,
}

/// Suffixes qui distinguent les onglets de même nom : le dossier du workspace quand ils
/// viennent de racines différentes (préfixé de l'hôte si deux racines ont le même nom),
/// le dossier parent dans une même racine. `None` : nom sans ambiguïté.
pub fn tab_suffixes<K: Clone + Eq + std::hash::Hash>(tabs: &[TabInfo<K>]) -> HashMap<K, Option<String>> {
    let mut out: HashMap<K, Option<String>> = tabs.iter().map(|t| (t.key.clone(), None)).collect();
    let mut by_name: BTreeMap<&str, Vec<&TabInfo<K>>> = BTreeMap::new();
    for t in tabs {
        by_name.entry(t.name.as_str()).or_default().push(t);
    }
    for group in by_name.values() {
        let files: BTreeSet<&str> = group.iter().map(|t| t.file.as_str()).collect();
        if files.len() < 2 {
            continue;
        }
        let folder_ids: BTreeSet<Option<i64>> = group.iter().map(|t| t.folder.as_ref().map(|f| f.id)).collect();
        let several = folder_ids.len() > 1;
        let mut label_count: HashMap<&str, BTreeSet<i64>> = HashMap::new();
        for t in group {
            if let Some(f) = &t.folder {
                label_count.entry(f.label.as_str()).or_default().insert(f.id);
            }
        }
        let folder_name = |f: &Option<TabFolder>| match f {
            None => tr("outside workspace", "hors workspace").to_string(),
            Some(f) if label_count.get(f.label.as_str()).is_some_and(|s| s.len() > 1) => {
                format!("{}:{}", f.host.as_deref().unwrap_or("local"), f.label)
            }
            Some(f) => f.label.clone(),
        };
        for t in group {
            let mut parts = Vec::new();
            if several {
                parts.push(folder_name(&t.folder));
            }
            let fid = t.folder.as_ref().map(|f| f.id);
            if group.iter().any(|o| o.file != t.file && o.folder.as_ref().map(|f| f.id) == fid) {
                parts.push(base_name(parent_path(&t.path)).to_string());
            }
            out.insert(t.key.clone(), (!parts.is_empty()).then(|| parts.join(" · ")));
        }
    }
    out
}

// --- Fichier `.inser-workspace` ------------------------------------------------------

pub const WORKSPACE_EXTENSION: &str = "inser-workspace";

/// Nom de fichier d'export : nom du workspace, sinon son dossier, sinon « workspace ».
pub fn export_file_name(name: Option<&str>, labels: &[String]) -> String {
    let base = match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => n.to_string(),
        None if labels.len() == 1 => labels[0].clone(),
        None => "workspace".into(),
    };
    let mut clean = String::new();
    let mut in_bad = false;
    for c in base.chars() {
        if "\\/:*?\"<>|".contains(c) {
            if !in_bad {
                clean.push('-');
            }
            in_bad = true;
        } else {
            clean.push(c);
            in_bad = false;
        }
    }
    let clean = clean.trim();
    format!("{}.{WORKSPACE_EXTENSION}", if clean.is_empty() { "workspace" } else { clean })
}

/// Ajoute l'extension si le dialogue ne l'a pas mise.
pub fn with_extension(file: &str) -> String {
    if file.to_lowercase().ends_with(&format!(".{WORKSPACE_EXTENSION}")) {
        file.to_string()
    } else {
        format!("{file}.{WORKSPACE_EXTENSION}")
    }
}

/// Message non bloquant d'un échec d'import.
pub fn import_error_message(e: &inser_core::store::StoreError) -> String {
    use inser_core::store::{StoreError, export::ImportErrorKind};
    match e {
        StoreError::Import(i) => match i.kind {
            ImportErrorKind::NotJson => {
                tr("This file isn’t an Inser workspace. Its contents aren’t valid JSON.", "Ce fichier n'est pas un workspace Inser : son contenu n'est pas du JSON valide.").into()
            }
            ImportErrorKind::BadFormat => tr_format!("Invalid Inser workspace file: {}", "Ce fichier n'est pas un workspace Inser valide : {}", i.message),
            ImportErrorKind::FutureVersion => {
                tr(
                    "This workspace was saved in a newer version of Inser. Update Inser to open it.",
                    "Ce workspace vient d'une version plus récente d'Inser : mettez Inser à jour pour l'ouvrir.",
                ).into()
            }
            ImportErrorKind::Io => tr_format!("Unable to read file: {}", "Lecture du fichier impossible : {}", i.message),
        },
        other => tr_format!("Import failed: {other}", "Import impossible : {other}"),
    }
}

/// Avertissement de la base prêt à afficher : majuscule et point final.
pub fn store_warning_text(warning: &str) -> String {
    let text = warning.trim();
    let mut chars = text.chars();
    let Some(first) = chars.next() else { return String::new() };
    let sentence: String = first.to_uppercase().chain(chars).collect();
    if sentence.ends_with(['.', '!', '?', '…']) { sentence } else { format!("{sentence}.") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::store::Workspace;

    fn local(id: i64, position: i64, path: &str) -> FolderRow {
        FolderRow { id, position, spec: FolderSpec::Local { path: path.into() } }
    }
    fn ssh(id: i64, position: i64, path: &str, alias: &str) -> FolderRow {
        FolderRow {
            id,
            position,
            spec: FolderSpec::Ssh { alias: alias.into(), user: "deploy".into(), host: "vps.example".into(), port: 22, path: path.into() },
        }
    }
    fn summary(name: Option<&str>, folders: Vec<FolderRow>) -> WorkspaceSummary {
        WorkspaceSummary {
            workspace: Workspace { id: 7, name: name.map(str::to_string), source_file: None, created_at: 0, last_opened: 1000 },
            folders,
        }
    }

    #[test]
    fn titres() {
        assert_eq!(recent_title(Some("Lab"), &[local(1, 0, "C:\\Lab\\inser")]), "Lab");
        let f = vec![local(2, 1, "C:\\Lab\\inser"), local(1, 0, "C:\\Lab\\api"), ssh(3, 2, "/srv/app/", "vps")];
        assert_eq!(recent_title(None, &f), "api, inser, app");
        assert_eq!(recent_title(Some("  "), &[local(1, 0, "/home/u/inser")]), "inser");
        assert_eq!(recent_title(None, &[]), "Empty workspace");
    }

    #[test]
    fn details_et_etiquettes() {
        assert_eq!(recent_detail(&[ssh(2, 1, "/srv/app", "vps"), local(1, 0, "C:\\Lab\\inser")]), "C:\\Lab\\inser · vps:/srv/app");
        assert_eq!(recent_detail(&[ssh(1, 0, "/srv", "vps.example")]), "deploy@vps.example:/srv");
        assert_eq!(recent_tag(&[local(1, 0, "/a")]), None);
        assert_eq!(recent_tag(&[ssh(1, 0, "/a", "vps"), ssh(2, 1, "/b", "vps")]).as_deref(), Some("SSH: vps"));
        assert_eq!(recent_tag(&[ssh(1, 0, "/a", "vps.example")]).as_deref(), Some("SSH: deploy@vps.example"));
        assert_eq!(
            recent_tag(&[ssh(1, 0, "/a", "vps"), local(2, 1, "/b"), ssh(3, 2, "/c", "box")]).as_deref(),
            Some("SSH: 2 hosts")
        );
        let item = recent_item(&summary(None, vec![ssh(1, 0, "/home/kev/lab/tools/errortrack", "vps")]), None);
        assert_eq!(item.title, "errortrack");
        assert_eq!(item.tag.as_deref(), Some("SSH: vps"));
        assert_eq!(item.location, "/home/kev/lab/tools");
        assert!(recent_item(&summary(Some("Lab"), vec![local(1, 0, "/a")]), Some(7)).current);
        assert!(!recent_item(&summary(Some("Lab"), vec![local(1, 0, "/a")]), Some(8)).current);
    }

    #[test]
    fn dossier_parent() {
        assert_eq!(parent_folder("/home/kev/lab/inser"), "/home/kev/lab");
        assert_eq!(parent_folder("/srv/app/"), "/srv");
        assert_eq!(parent_folder("/srv"), "/");
        assert_eq!(parent_folder("/"), "/");
        assert_eq!(parent_folder("C:\\Lab\\inser"), "C:\\Lab");
        assert_eq!(parent_folder("C:\\Lab"), "C:\\");
        assert_eq!(parent_folder("C:\\"), "C:\\");
        assert_eq!(parent_folder("C:/Lab"), "C:/");
        assert_eq!(parent_folder("\\\\nas\\partage\\projet"), "\\\\nas\\partage");
        assert_eq!(parent_folder("inser"), "inser");
    }

    #[test]
    fn emplacements() {
        assert_eq!(recent_location(&[local(1, 0, "C:\\Lab\\inser")]), "C:\\Lab");
        assert_eq!(recent_location(&[ssh(1, 0, "/srv/app", "vps")]), "/srv");
        assert_eq!(recent_location(&[local(2, 1, "C:\\Lab\\inser"), local(1, 0, "C:\\Lab\\api")]), "C:\\Lab\\api · C:\\Lab\\inser");
        assert_eq!(recent_location(&[ssh(1, 0, "/srv/a", "vps"), ssh(2, 1, "/srv/b", "vps")]), "/srv/a · /srv/b");
        assert_eq!(recent_location(&[local(1, 0, "C:\\Lab"), ssh(2, 1, "/srv", "vps")]), "C:\\Lab · vps:/srv");
        assert_eq!(recent_location(&[ssh(1, 0, "/a", "vps"), ssh(2, 1, "/b", "box")]), "vps:/a · box:/b");
        assert_eq!(recent_location(&[]), "");
    }

    #[test]
    fn dates_relatives() {
        let at = |y, mo, d, h, mi| Local.with_ymd_and_hms(y, mo, d, h, mi, 0).single().unwrap().timestamp_millis();
        let now = at(2026, 11, 29, 15, 0);
        assert_eq!(relative_date(now - 10_000, now), "just now");
        assert_eq!(relative_date(now - 60_000, now), "1 minute ago");
        assert_eq!(relative_date(now - 5 * 60_000, now), "5 minutes ago");
        assert_eq!(relative_date(now - 3_600_000, now), "1 hour ago");
        assert_eq!(relative_date(now - 3 * 3_600_000, now), "3 hours ago");
        assert_eq!(relative_date(at(2026, 11, 28, 23, 0), now), "yesterday");
        assert_eq!(relative_date(at(2026, 11, 27, 16, 0), now), "2 days ago");
        assert_eq!(relative_date(at(2026, 11, 26, 9, 0), now), "3 days ago");
        assert_eq!(relative_date(at(2026, 3, 12, 9, 0), now), "March 12");
        assert_eq!(relative_date(at(2024, 3, 12, 9, 0), now), "March 12, 2024");
        assert_eq!(relative_date(now + 60_000, now), "just now");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(relative_date(now - 10_000, now), "à l'instant");
            assert_eq!(relative_date(now - 60_000, now), "il y a 1 minute");
            assert_eq!(relative_date(now - 3 * 3_600_000, now), "il y a 3 heures");
            assert_eq!(relative_date(at(2026, 11, 28, 23, 0), now), "hier");
            assert_eq!(relative_date(at(2026, 11, 27, 16, 0), now), "avant-hier");
            assert_eq!(relative_date(at(2026, 3, 12, 9, 0), now), "12 mars");
            assert_eq!(relative_date(at(2024, 3, 12, 9, 0), now), "12 mars 2024");
        });
    }

    #[test]
    fn les_noms_et_chemins_distants_ne_sont_pas_traduits() {
        let folders = [ssh(1, 0, "/dépôt/Annuler", "vps"), ssh(2, 1, "/workspace/Save", "box")];
        assert_eq!(recent_title(None, &folders), "Annuler, Save");
        assert_eq!(recent_tag(&folders).as_deref(), Some("SSH: 2 hosts"));
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(recent_title(None, &folders), "Annuler, Save");
            assert_eq!(recent_detail(&folders), "vps:/dépôt/Annuler · box:/workspace/Save");
            assert_eq!(recent_tag(&folders).as_deref(), Some("SSH : 2 hôtes"));
        });
    }

    fn tab(key: &str, path: &str, folder: Option<TabFolder>, file: Option<&str>) -> TabInfo<String> {
        TabInfo {
            key: key.into(),
            file: file.unwrap_or(key).into(),
            name: path.rsplit('/').next().unwrap().into(),
            path: path.into(),
            folder,
        }
    }
    fn f(id: i64, label: &str, host: Option<&str>) -> Option<TabFolder> {
        Some(TabFolder { id, label: label.into(), host: host.map(str::to_string) })
    }

    #[test]
    fn suffixes_d_onglets() {
        let out = tab_suffixes(&[tab("a", "/api/src/main.rs", f(1, "api", None), None), tab("b", "/web/src/lib.rs", f(2, "web", None), None)]);
        assert!(out.values().all(Option::is_none));
        let out = tab_suffixes(&[
            tab("a", "/api/src/main.rs", f(1, "api", None), None),
            tab("b", "/web/src/main.rs", f(2, "web", None), None),
            tab("c", "/web/README.md", f(2, "web", None), None),
        ]);
        assert_eq!(out["a"].as_deref(), Some("api"));
        assert_eq!(out["b"].as_deref(), Some("web"));
        assert_eq!(out["c"], None);
        let out = tab_suffixes(&[tab("a", "/api/main.rs", f(1, "api", None), None), tab("diff:a", "/api/main.rs", f(1, "api", None), Some("a"))]);
        assert_eq!(out["a"], None);
        assert_eq!(out["diff:a"], None);
        let out = tab_suffixes(&[tab("a", "/srv/app/main.rs", f(3, "app", Some("vps")), None), tab("b", "C:/app/main.rs", f(4, "app", None), None)]);
        assert_eq!(out["a"].as_deref(), Some("vps:app"));
        assert_eq!(out["b"].as_deref(), Some("local:app"));
        let out = tab_suffixes(&[
            tab("a", "/api/src/mod.rs", f(1, "api", None), None),
            tab("b", "/api/src/net/mod.rs", f(1, "api", None), None),
            tab("c", "/web/mod.rs", f(2, "web", None), None),
        ]);
        assert_eq!(out["a"].as_deref(), Some("api · src"));
        assert_eq!(out["b"].as_deref(), Some("api · net"));
        assert_eq!(out["c"].as_deref(), Some("web"));
        let out = tab_suffixes(&[tab("a", "/api/main.rs", f(1, "api", None), None), tab("b", "/tmp/main.rs", None, None)]);
        assert_eq!(out["a"].as_deref(), Some("api"));
        assert_eq!(out["b"].as_deref(), Some("outside workspace"));
    }

    #[test]
    fn fichier_de_workspace() {
        assert_eq!(export_file_name(Some("Mon: lab"), &[]), "Mon- lab.inser-workspace");
        assert_eq!(export_file_name(None, &["inser".into()]), "inser.inser-workspace");
        assert_eq!(export_file_name(None, &["a".into(), "b".into()]), "workspace.inser-workspace");
        assert_eq!(export_file_name(Some("///"), &[]), "-.inser-workspace");
        assert_eq!(with_extension("C:\\x\\lab"), "C:\\x\\lab.inser-workspace");
        assert_eq!(with_extension("C:\\x\\lab.INSER-WORKSPACE"), "C:\\x\\lab.INSER-WORKSPACE");
        assert_eq!(store_warning_text("  les workspaces n'ont pas pu être lus "), "Les workspaces n'ont pas pu être lus.");
        assert_eq!(store_warning_text("Fini !"), "Fini !");
        assert_eq!(store_warning_text(""), "");
    }
}
