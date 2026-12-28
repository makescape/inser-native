//! Catalogue local des sessions (port de `catalog.ts`, lot 2, AC-2.2 à AC-2.6) : ce que la
//! fenêtre retient d'une session et que le harness n'a pas (titre choisi, épingle, non lue,
//! archive, chat latéral). Pur ; le store le garde (`CATALOG_KEY`) et le revalide à la lecture.
//! Perdu, il ne coûte que ces choix : les sessions restent dans le journal du harness.
//!
//! Les fonctions rendent un nouveau catalogue ; « inchangé : le même objet » de l'original se
//! lit ici par l'égalité (`==`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::harness::is_task_id;

fn is_false(b: &bool) -> bool {
    !*b
}

/// Place d'une carte déplacée dans Studio. Le rang départage les cartes à la même
/// milliseconde sans jamais modifier les dates du journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardOrder {
    pub slot: i64,
    pub rank: usize,
    pub placed: i64,
}

/// Ce que la fenêtre retient d'une session ; une entrée vide n'est pas gardée.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEntry {
    /// Titre choisi (« Renommer ») : remplace partout celui tiré du transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// En tête de liste.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pinned: bool,
    #[serde(default, rename = "cardOrder", skip_serializing_if = "Option::is_none")]
    pub card_order: Option<CardOrder>,
    /// Point sur la carte jusqu'à son ouverture.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unread: bool,
    /// Archivée à cette heure (ms) : hors de la liste, des volets et du Board.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived: Option<i64>,
    /// Archive importée du harness. Si `archived` est vide, l'utilisateur l'a restaurée
    /// ici. Le prochain chargement respecte ce choix, sans écrire dans le profil partagé.
    #[serde(default, rename = "harnessArchived", skip_serializing_if = "is_false")]
    pub harness_archived: bool,
    /// Le chat latéral de cette session : jamais dans la liste, le Board ni la palette.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
    /// Classée par l'utilisateur à cette heure (ms), voir [`crate::inbox`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled: Option<i64>,
    /// Remise en vue par l'utilisateur à cette heure (ms) : elle ne se classe pas seule aussitôt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<i64>,
    /// Reportée jusqu'à cette heure (ms), et depuis quand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snoozed: Option<i64>,
    #[serde(default, rename = "snoozedAt", skip_serializing_if = "Option::is_none")]
    pub snoozed_at: Option<i64>,
    /// Vue pour la dernière fois à cette heure (ms), notée quand elle a échoué.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visited: Option<i64>,
    /// Le nom de la règle programmée qui l'a lancée.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    /// Un tour y travaillait, tenu par le service en arrière-plan, quand la fenêtre l'a vue pour la
    /// dernière fois : s'il a fini sans elle, la session est non lue.
    #[serde(default, skip_serializing_if = "is_false")]
    pub awaited: bool,
}

impl CatalogEntry {
    /// Une nouvelle activité replace naturellement une carte non épinglée.
    pub(crate) fn order_at(&self, activity: Option<i64>) -> Option<CardOrder> {
        self.card_order.filter(|order| self.pinned || activity.is_none_or(|at| at <= order.placed))
    }

    pub fn is_empty(&self) -> bool {
        self == &CatalogEntry::default()
    }
}

/// Par id de tâche.
pub type Catalog = BTreeMap<String, CatalogEntry>;

pub const CATALOG_KEY: &str = "inser.agents.catalog";

/// Longueur au plus d'un titre choisi (caractères).
pub const TITLE_MAX: usize = 200;

/// Un titre choisi : une ligne, sans blancs aux bords, borné ; `None` s'il est vide.
pub fn clean_title(title: &str) -> Option<String> {
    let line = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() { None } else { Some(line.chars().take(TITLE_MAX).collect()) }
}

/// Le catalogue gardé, revalidé entrée par entrée : un id ou un champ invalide est oublié.
pub fn parse_catalog(raw: &Value) -> Catalog {
    let mut out = Catalog::new();
    let Some(map) = raw.as_object() else { return out };
    for (id, value) in map {
        let Some(v) = value.as_object().filter(|_| is_task_id(id)) else { continue };
        let at = |key: &str| v.get(key).and_then(Value::as_i64).filter(|at| *at >= 0);
        let entry = CatalogEntry {
            settled: at("settled"),
            kept: at("kept"),
            snoozed: at("snoozed"),
            snoozed_at: at("snoozedAt"),
            visited: at("visited"),
            rule: v.get("rule").and_then(Value::as_str).and_then(clean_title),
            awaited: v.get("awaited") == Some(&Value::Bool(true)),
            title: v.get("title").and_then(Value::as_str).and_then(clean_title),
            pinned: v.get("pinned") == Some(&Value::Bool(true)),
            card_order: v.get("cardOrder").and_then(|order| serde_json::from_value::<CardOrder>(order.clone()).ok())
                .filter(|order| order.slot >= 0 && order.placed >= 0),
            unread: v.get("unread") == Some(&Value::Bool(true)),
            archived: v.get("archived").and_then(Value::as_f64).filter(|a| a.is_finite() && *a >= 0.0).map(|a| a as i64),
            harness_archived: v.get("harnessArchived") == Some(&Value::Bool(true)),
            side: v.get("side").and_then(Value::as_str).filter(|s| is_task_id(s) && s != id).map(str::to_string),
        };
        if !entry.is_empty() {
            out.insert(id.clone(), entry);
        }
    }
    out
}

/// `catalog` avec l'entrée de `id` changée ; une entrée devenue vide part.
fn patch(catalog: &Catalog, id: &str, change: impl FnOnce(&mut CatalogEntry)) -> Catalog {
    let mut entry = catalog.get(id).cloned().unwrap_or_default();
    change(&mut entry);
    let mut out = catalog.clone();
    if entry.is_empty() {
        out.remove(id);
    } else {
        out.insert(id.to_string(), entry);
    }
    out
}

/// Renomme ; un titre vide (ou `None`) rend celui du transcript.
pub fn set_title(catalog: &Catalog, id: &str, title: Option<&str>) -> Catalog {
    patch(catalog, id, |e| e.title = title.and_then(clean_title))
}

pub fn set_pinned(catalog: &Catalog, id: &str, on: bool) -> Catalog {
    patch(catalog, id, |e| {
        if e.pinned != on {
            e.card_order = None;
            e.pinned = on;
        }
    })
}

pub fn set_unread(catalog: &Catalog, id: &str, on: bool) -> Catalog {
    patch(catalog, id, |e| e.unread = on)
}

pub fn set_rule(catalog: &Catalog, id: &str, name: &str) -> Catalog {
    patch(catalog, id, |e| e.rule = clean_title(name))
}

pub fn set_awaited(catalog: &Catalog, id: &str, on: bool) -> Catalog {
    if catalog.get(id).is_some_and(|e| e.awaited) == on {
        return catalog.clone();
    }
    patch(catalog, id, |e| e.awaited = on)
}

/// Classe (`Some`) ou remet en vue à `now`.
pub fn set_settled(catalog: &Catalog, id: &str, on: bool, now: i64) -> Catalog {
    patch(catalog, id, |e| {
        (e.settled, e.kept) = if on { (Some(now), None) } else { (None, Some(now)) };
        (e.snoozed, e.snoozed_at) = (None, None);
        if on {
            (e.pinned, e.unread) = (false, false);
            e.card_order = None;
        }
    })
}

/// Reporte jusqu'à `until`, ou réveille (`None`).
pub fn set_snoozed(catalog: &Catalog, id: &str, until: Option<i64>, now: i64) -> Catalog {
    patch(catalog, id, |e| {
        (e.snoozed, e.snoozed_at) = (until, until.map(|_| now));
        // Une session classée qu'on reporte, ou qu'on réveille, est de nouveau en jeu.
        if e.settled.take().is_some() {
            e.kept = Some(now);
        }
    })
}

/// La session est ouverte à l'écran : lue, réveillée, son échec est vu.
pub fn set_visited(catalog: &Catalog, id: &str, failed: bool, woke: bool, now: i64) -> Catalog {
    patch(catalog, id, |e| {
        e.unread = false;
        if woke {
            (e.snoozed, e.snoozed_at) = (None, None);
        }
        if failed {
            e.visited = Some(now);
        }
    })
}

/// Un message part ou un tour commence : la session revient devant.
pub fn set_resumed(catalog: &Catalog, id: &str) -> Catalog {
    match catalog.get(id) {
        Some(e) if e.settled.is_some() || e.snoozed.is_some() || e.kept.is_some() => patch(catalog, id, |e| {
            (e.settled, e.kept, e.snoozed, e.snoozed_at) = (None, None, None, None);
        }),
        _ => catalog.clone(),
    }
}

/// Archive à `at` (ms), ou restaure (`None`).
pub fn set_archived(catalog: &Catalog, id: &str, at: Option<i64>) -> Catalog {
    patch(catalog, id, |e| {
        e.archived = at;
        if at.is_some() {
            e.harness_archived = false;
        }
    })
}

/// Une archive venue du harness ne remplace jamais l'archivage choisi dans la fenêtre.
pub(crate) fn import_archive(catalog: &mut Catalog, id: &str, at: Option<i64>) {
    if let Some(at) = at {
        let entry = catalog.entry(id.into()).or_default();
        if !entry.harness_archived && entry.archived.is_none() {
            entry.archived = Some(at.max(0));
            entry.harness_archived = true;
        }
    } else if let Some(entry) = catalog.get_mut(id).filter(|e| e.harness_archived) {
        entry.archived = None;
        entry.harness_archived = false;
        if entry.is_empty() {
            catalog.remove(id);
        }
    }
}

/// Oublie une session (supprimée).
pub fn forget(catalog: &Catalog, id: &str) -> Catalog {
    patch(catalog, id, |e| *e = CatalogEntry::default())
}

pub fn is_archived(catalog: &Catalog, id: &str) -> bool {
    catalog.get(id).is_some_and(|e| e.archived.is_some())
}

/// Marque `id` comme le chat latéral de `of` (ou retire la marque : `None`).
pub fn set_side(catalog: &Catalog, id: &str, of: Option<&str>) -> Catalog {
    patch(catalog, id, |e| e.side = of.map(str::to_string))
}

/// Un chat latéral : caché de la liste, du Board et de la palette.
pub fn is_side(catalog: &Catalog, id: &str) -> bool {
    catalog.get(id).is_some_and(|e| e.side.is_some())
}

/// Hors de la liste : archivée, ou chat latéral d'une autre session.
pub fn is_hidden(catalog: &Catalog, id: &str) -> bool {
    is_archived(catalog, id) || is_side(catalog, id)
}

/// Les chats latéraux de `of`.
pub fn sides_of(catalog: &Catalog, of: &str) -> Vec<String> {
    catalog.iter().filter(|(_, e)| e.side.as_deref() == Some(of)).map(|(id, _)| id.clone()).collect()
}

/// Les épinglées d'abord, l'ordre reçu gardé dans chaque groupe.
pub fn pinned_first(ids: &[String], catalog: &Catalog) -> Vec<String> {
    let pinned = |id: &String| catalog.get(id).is_some_and(|e| e.pinned);
    ids.iter().filter(|id| pinned(id)).chain(ids.iter().filter(|id| !pinned(id))).cloned().collect()
}

/// Les archivées, la plus récemment archivée d'abord ; `known` filtre les sessions encore connues.
pub fn archived_ids(catalog: &Catalog, known: impl Fn(&str) -> bool) -> Vec<String> {
    let mut out: Vec<(&String, i64)> =
        catalog.iter().filter_map(|(id, e)| e.archived.filter(|_| known(id)).map(|at| (id, at))).collect();
    out.sort_by_key(|e| std::cmp::Reverse(e.1));
    out.into_iter().map(|(id, _)| id.clone()).collect()
}

// ---------- projets ajoutés (AC-2.5) ----------

pub const PROJECTS_KEY: &str = "inser.agents.projects";

/// Projets gardés au plus.
const PROJECTS_MAX: usize = 200;

/// Clé d'un dossier : sans casse ni séparateur final, `/` partout.
pub fn folder_key(path: &str) -> String {
    path.replace('\\', "/").trim_end_matches('/').to_lowercase()
}

/// Vrai si `path` est `folder`, ou l'un de ses sous-dossiers.
pub fn under(path: &str, folder: &str) -> bool {
    folder_key(path).strip_prefix(&folder_key(folder)).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Un chemin absolu : `C:\…`, `C:/…`, `\\serveur\…` ou `/…`.
fn absolute(path: &str) -> bool {
    let b = path.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
        || path.starts_with("\\\\")
        || path.starts_with('/')
}

/// Les projets gardés, revalidés : chemins absolus, sans doublon, bornés.
pub fn parse_projects(raw: &Value) -> Vec<String> {
    let Some(list) = raw.as_array() else { return Vec::new() };
    let mut out: Vec<String> = Vec::new();
    for path in list.iter().filter_map(Value::as_str) {
        if !absolute(path.trim()) {
            continue;
        }
        if !out.iter().any(|p| folder_key(p) == folder_key(path)) {
            out.push(path.trim().to_string());
        }
    }
    out.truncate(PROJECTS_MAX);
    out
}

/// Le moteur et les écritures exigent une liste complète, sans aucune
/// entrée écartée, normalisée ou tronquée par la lecture de la barre latérale.
pub(crate) fn valid_projects(projects: &[String]) -> bool {
    let mut keys = std::collections::HashSet::new();
    projects.len() <= PROJECTS_MAX && projects.iter().all(|path| {
        absolute(path) && path.trim() == path && !path.chars().any(char::is_control) && keys.insert(folder_key(path))
    })
}

/// Ajoute un projet en tête ; déjà là : la même liste.
pub fn with_project(list: &[String], path: &str) -> Vec<String> {
    if list.iter().any(|p| folder_key(p) == folder_key(path)) {
        return list.to_vec();
    }
    std::iter::once(path.to_string()).chain(list.iter().cloned()).take(PROJECTS_MAX).collect()
}

/// Retire un projet, avec ses worktrees ajoutés à la main : la barre les montre ensemble.
/// Absent : la même liste.
pub fn without_project(list: &[String], path: &str) -> Vec<String> {
    list.iter().filter(|p| !crate::derive::same_project(p, path)).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const A: &str = "desk-1795940000000-aaaaaa";
    const B: &str = "desk-1795941000000-bbbbbb";
    const C: &str = "desk-1795942000000-cccccc";

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// La barre range un worktree ajouté à la main sous son projet : le retirer les retire ensemble.
    #[test]
    fn retirer_un_projet_retire_ses_worktrees_ajoutes() {
        let list = ids(&["/src/app.worktrees/essai", "/src/autre", "/src/app", "/src/app-2"]);
        assert_eq!(without_project(&list, "/src/app"), ids(&["/src/autre", "/src/app-2"]));
        assert_eq!(without_project(&list, "/src/absent"), list);
    }

    #[test]
    fn archive_du_harness_et_choix_local_restent_distincts() {
        let mut catalog = Catalog::default();
        import_archive(&mut catalog, A, Some(11));
        assert_eq!(archived_ids(&catalog, |_| true), ids(&[A]));
        catalog = set_archived(&catalog, A, None);
        catalog = parse_catalog(&json!(catalog));
        import_archive(&mut catalog, A, Some(23));
        assert!(!is_archived(&catalog, A));
        import_archive(&mut catalog, A, None);
        assert!(catalog.is_empty());
        catalog = set_archived(&catalog, A, Some(42));
        import_archive(&mut catalog, A, Some(51));
        import_archive(&mut catalog, A, None);
        assert_eq!(catalog[A].archived, Some(42));
    }

    // « catalogue : relu champ par champ, ce qui est invalide est oublié »
    #[test]
    fn parse_forgets_invalid() {
        assert!(parse_catalog(&Value::Null).is_empty());
        assert!(parse_catalog(&json!([1, 2])).is_empty());
        let c = parse_catalog(&json!({
            A: { "title": "  Mon\n titre  ", "pinned": true, "unread": "oui", "archived": 12 },
            B: { "pinned": 1, "archived": -3, "title": "   " },
            "pas-une-tache": { "pinned": true },
            C: "texte",
        }));
        let mut want = Catalog::new();
        want.insert(A.into(), CatalogEntry { title: Some("Mon titre".into()), pinned: true, archived: Some(12), ..Default::default() });
        assert_eq!(c, want);
        // Forme JSON gardée : seuls les champs posés.
        assert_eq!(serde_json::to_value(&c).unwrap(), json!({ A: { "title": "Mon titre", "pinned": true, "archived": 12 } }));
    }

    // « catalogue : un titre est une ligne bornée ; vide, il rend celui du transcript »
    #[test]
    fn title_is_bounded_line() {
        assert_eq!(clean_title(&"x".repeat(TITLE_MAX + 10)).map(|t| t.chars().count()), Some(TITLE_MAX));
        assert_eq!(clean_title(" \n "), None);
        let c = set_title(&Catalog::new(), A, Some("Nouveau nom"));
        assert_eq!(c[A], CatalogEntry { title: Some("Nouveau nom".into()), ..Default::default() });
        let c = set_title(&c, A, Some("  "));
        assert!(c.is_empty());
        assert_eq!(set_title(&c, A, None), c);
    }

    // « catalogue : épingle, non lue, archive ; une entrée vide part, un changement nul rend le même objet »
    #[test]
    fn pin_unread_archive() {
        let mut c = set_pinned(&Catalog::new(), A, true);
        c = set_unread(&c, A, true);
        c = set_archived(&c, B, Some(50));
        assert_eq!(c[A], CatalogEntry { pinned: true, unread: true, ..Default::default() });
        assert_eq!(c[B], CatalogEntry { archived: Some(50), ..Default::default() });
        assert_eq!(set_pinned(&c, A, true), c);
        assert!(is_archived(&c, B));
        c = set_archived(&c, B, None);
        assert!(!c.contains_key(B));
        assert!(!is_archived(&c, B));
        c = forget(&c, A);
        assert!(c.is_empty());
    }

    // « catalogue : les épinglées en tête, dans l'ordre reçu ; les archivées, la plus récente d'abord »
    #[test]
    fn pinned_first_and_archived_order() {
        let c = set_pinned(&set_pinned(&Catalog::new(), C, true), B, true);
        assert_eq!(pinned_first(&ids(&[A, B, C]), &c), ids(&[B, C, A]));
        let archived = set_archived(&set_archived(&set_archived(&Catalog::new(), A, Some(10)), B, Some(30)), C, Some(20));
        assert_eq!(archived_ids(&archived, |_| true), ids(&[B, C, A]));
        assert_eq!(archived_ids(&archived, |id| id != C), ids(&[B, A]));
    }

    // « projets ajoutés (AC-2.5) : relus, sans doublon de dossier ni chemin relatif ; ajouter en tête, retirer »
    #[test]
    fn added_projects() {
        assert!(parse_projects(&Value::Null).is_empty());
        assert_eq!(
            parse_projects(&json!(["C:/Projets/a", "c:\\projets\\A\\", "", 3, "relatif/b", "/home/me/c", "\\\\serveur\\partage\\d"])),
            ids(&["C:/Projets/a", "/home/me/c", "\\\\serveur\\partage\\d"])
        );
        let list = with_project(&ids(&["C:/Projets/a"]), "D:\\b");
        assert_eq!(list, ids(&["D:\\b", "C:/Projets/a"]));
        assert_eq!(with_project(&list, "c:\\projets\\a\\"), list);
        assert_eq!(without_project(&list, "c:/PROJETS/a"), ids(&["D:\\b"]));
        assert_eq!(without_project(&list, "ailleurs"), list);
    }

    #[test]
    fn sides_and_hidden() {
        let c = set_side(&Catalog::new(), B, Some(A));
        assert!(is_side(&c, B) && is_hidden(&c, B) && !is_hidden(&c, A));
        assert_eq!(sides_of(&c, A), ids(&[B]));
        // Une session n'est pas son propre chat latéral.
        assert!(parse_catalog(&json!({ A: { "side": A } })).is_empty());
    }
}
