//! Onglets des terminaux (features/terminal/store.ts) : logique pure, testable seule.

use inser_ui::workspace::FolderId;

/// Un onglet de terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalTab {
    /// Identifiant local, connu avant que le shell soit lancé.
    pub key: u64,
    /// Nom du shell (`pwsh`, `bash`…), connu une fois lancé.
    pub shell: Option<String>,
    /// Code de sortie, une fois le shell terminé.
    pub exit_code: Option<i32>,
    pub exited: bool,
    /// Racine du terminal (`None` : dossier personnel local).
    pub folder_id: Option<FolderId>,
    /// Nom de cette racine, montré quand les terminaux sont dans plusieurs dossiers.
    pub folder: Option<String>,
}

impl TerminalTab {
    pub fn new(key: u64, folder: Option<(FolderId, String)>) -> Self {
        let (folder_id, folder) = match folder {
            Some((id, label)) => (Some(id), Some(label)),
            None => (None, None),
        };
        Self { key, shell: None, exit_code: None, exited: false, folder_id, folder }
    }
}

/// Libellé d'un onglet : nom du shell, suivi de son dossier si les terminaux
/// sont dans plusieurs dossiers, numéroté s'il y en a plusieurs du même nom.
pub fn tab_label(tabs: &[TerminalTab], tab: &TerminalTab) -> String {
    let mut folders: Vec<Option<FolderId>> = tabs.iter().map(|t| t.folder_id).collect();
    folders.sort();
    folders.dedup();
    let several = folders.len() > 1;
    let named = |t: &TerminalTab| {
        let shell = t.shell.as_deref().unwrap_or("Terminal");
        match (&t.folder, several) {
            (Some(folder), true) => format!("{shell} · {folder}"),
            _ => shell.to_string(),
        }
    };
    let name = named(tab);
    let same: Vec<&TerminalTab> = tabs.iter().filter(|t| named(t) == name).collect();
    if same.len() > 1 {
        let index = same.iter().position(|t| t.key == tab.key).unwrap_or(0);
        format!("{name} {}", index + 1)
    } else {
        name
    }
}

/// Onglet actif après la fermeture de `key` : le même s'il n'est pas fermé, sinon
/// celui qui prend sa place (ou le précédent s'il était le dernier).
pub fn next_active(tabs: &[TerminalTab], active: Option<u64>, key: u64) -> Option<u64> {
    let Some(index) = tabs.iter().position(|t| t.key == key) else {
        return active;
    };
    if active != Some(key) {
        return active;
    }
    let rest: Vec<&TerminalTab> = tabs.iter().filter(|t| t.key != key).collect();
    if rest.is_empty() {
        return None;
    }
    Some(rest[index.min(rest.len() - 1)].key)
}

/// Onglet voisin (flèches gauche et droite de la liste des onglets), en boucle.
pub fn neighbor(tabs: &[TerminalTab], key: u64, step: isize) -> Option<u64> {
    let index = tabs.iter().position(|t| t.key == key)? as isize;
    let len = tabs.len() as isize;
    Some(tabs[((index + step).rem_euclid(len)) as usize].key)
}

/// Dossier de départ d'un terminal restauré (sessionState.ts : `folderPart`) : celui
/// enregistré s'il est encore dans la racine, sinon la racine (dossier déplacé).
pub fn restore_cwd(root: &str, cwd: &str) -> String {
    if crate::target::is_inside(root, cwd) { cwd.to_string() } else { root.to_string() }
}

/// Range les terminaux restaurés dans l'ordre enregistré (sessionState.ts : `orderRestored`),
/// quel que soit l'ordre des montages : les places qu'ils occupent sont reprises par eux,
/// triés par rang ; les autres terminaux ne bougent pas.
pub fn order_restored(keys: &[u64], rank: &std::collections::HashMap<u64, usize>) -> Vec<u64> {
    let mut restored: Vec<u64> = keys.iter().copied().filter(|k| rank.contains_key(k)).collect();
    restored.sort_by_key(|k| rank[k]);
    let mut next = restored.into_iter();
    keys.iter().map(|k| if rank.contains_key(k) { next.next().unwrap_or(*k) } else { *k }).collect()
}

/// Terminaux de la session dans l'ordre enregistré : les ouverts dans l'ordre des onglets
/// (avec leur rang s'ils ont été restaurés), et ceux qui attendent le montage de leur racine
/// remis à leur rang, avant le premier ouvert de rang supérieur. Chacun une seule fois.
pub fn session_order<T>(open: Vec<(Option<usize>, T)>, mut pending: Vec<(usize, T)>) -> Vec<T> {
    pending.sort_by_key(|(rank, _)| *rank);
    let mut waiting = pending.into_iter().peekable();
    let mut out = Vec::new();
    for (rank, item) in open {
        if let Some(rank) = rank {
            while let Some((_, p)) = waiting.next_if(|(r, _)| *r < rank) {
                out.push(p);
            }
        }
        out.push(item);
    }
    out.extend(waiting.map(|(_, p)| p));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(key: u64, shell: Option<&str>, folder: Option<(FolderId, &str)>) -> TerminalTab {
        let mut t = TerminalTab::new(key, folder.map(|(id, l)| (id, l.to_string())));
        t.shell = shell.map(str::to_string);
        t
    }

    #[test]
    fn libelle_du_shell_puis_terminal_tant_qu_il_n_est_pas_lance() {
        let tabs = vec![tab(1, Some("pwsh"), None), tab(2, None, None)];
        assert_eq!(tab_label(&tabs, &tabs[0]), "pwsh");
        assert_eq!(tab_label(&tabs, &tabs[1]), "Terminal");
    }

    #[test]
    fn libelles_numerotes_quand_ils_se_repetent() {
        let tabs = vec![tab(1, Some("bash"), None), tab(2, Some("bash"), None), tab(3, Some("pwsh"), None)];
        assert_eq!(tab_label(&tabs, &tabs[0]), "bash 1");
        assert_eq!(tab_label(&tabs, &tabs[1]), "bash 2");
        assert_eq!(tab_label(&tabs, &tabs[2]), "pwsh");
    }

    #[test]
    fn dossier_montre_quand_les_terminaux_sont_dans_plusieurs_dossiers() {
        let tabs = vec![tab(1, Some("bash"), Some((1, "app"))), tab(2, Some("bash"), Some((2, "api")))];
        assert_eq!(tab_label(&tabs, &tabs[0]), "bash · app");
        assert_eq!(tab_label(&tabs, &tabs[1]), "bash · api");
        // Un seul dossier : pas de suffixe.
        let tabs = vec![tab(1, Some("bash"), Some((1, "app"))), tab(2, Some("bash"), Some((1, "app")))];
        assert_eq!(tab_label(&tabs, &tabs[0]), "bash 1");
    }

    #[test]
    fn fermeture_de_l_onglet_actif() {
        let tabs = vec![tab(1, None, None), tab(2, None, None), tab(3, None, None)];
        assert_eq!(next_active(&tabs, Some(2), 2), Some(3));
        assert_eq!(next_active(&tabs, Some(3), 3), Some(2));
        assert_eq!(next_active(&tabs, Some(1), 3), Some(1));
        assert_eq!(next_active(&tabs[..1], Some(1), 1), None);
        assert_eq!(next_active(&tabs, Some(1), 9), Some(1));
    }

    #[test]
    fn voisins_en_boucle() {
        let tabs = vec![tab(1, None, None), tab(2, None, None), tab(3, None, None)];
        assert_eq!(neighbor(&tabs, 1, -1), Some(3));
        assert_eq!(neighbor(&tabs, 3, 1), Some(1));
        assert_eq!(neighbor(&tabs, 2, 1), Some(3));
        assert_eq!(neighbor(&tabs, 9, 1), None);
    }

    #[test]
    fn ordre_des_terminaux_restaures() {
        let rank = std::collections::HashMap::from([(5, 2), (7, 0), (9, 1)]);
        // 3 n'est pas restauré : il garde sa place.
        assert_eq!(order_restored(&[5, 3, 7, 9], &rank), vec![7, 3, 9, 5]);
        assert_eq!(order_restored(&[1, 2], &rank), vec![1, 2]);
    }

    #[test]
    fn terminaux_en_attente_remis_a_leur_rang() {
        // Enregistrés : A(0) B(1, racine absente) C(2) ; N ouvert depuis, sans rang.
        assert_eq!(session_order(vec![(Some(0), "A"), (None, "N"), (Some(2), "C")], vec![(1, "B")]), vec!["A", "N", "B", "C"]);
        // Tous en attente : l'ordre des rangs, quel que soit l'ordre reçu.
        assert_eq!(session_order(Vec::new(), vec![(2, "C"), (0, "A"), (1, "B")]), vec!["A", "B", "C"]);
        // Rangs en attente après tous les ouverts : à la fin.
        assert_eq!(session_order(vec![(Some(0), "A")], vec![(3, "D"), (1, "B")]), vec!["A", "B", "D"]);
        // Deux terminaux identiques restent deux.
        assert_eq!(session_order(vec![(Some(1), "x")], vec![(0, "x")]), vec!["x", "x"]);
        assert_eq!(session_order::<&str>(Vec::new(), Vec::new()), Vec::<&str>::new());
    }

    #[test]
    fn redemarrages_successifs_sans_doublon_ni_changement_d_ordre() {
        // A(12) ouvert, B(14) introuvable à chaque démarrage, C(12) ouvert : la liste publiée
        // devient la session suivante, et ne bouge plus.
        let mut saved = vec![(12, "A"), (14, "B"), (12, "C")];
        for _ in 0..4 {
            let open: Vec<(Option<usize>, (i32, &str))> =
                saved.iter().enumerate().filter(|(_, t)| t.0 == 12).map(|(r, t)| (Some(r), *t)).collect();
            let pending: Vec<(usize, (i32, &str))> = saved.iter().enumerate().filter(|(_, t)| t.0 == 14).map(|(r, t)| (r, *t)).collect();
            saved = session_order(open, pending);
            assert_eq!(saved, vec![(12, "A"), (14, "B"), (12, "C")]);
        }
    }

    #[test]
    fn dossier_de_depart_restaure() {
        assert_eq!(restore_cwd("/home/a/app", "/home/a/app/src"), "/home/a/app/src");
        assert_eq!(restore_cwd("/home/a/app", "/home/a/other"), "/home/a/app");
        assert_eq!(restore_cwd(r"C:\code\app", r"c:\Code\app\web"), r"c:\Code\app\web");
    }
}
