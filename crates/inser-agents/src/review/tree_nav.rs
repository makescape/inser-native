//! Clavier d'un arbre (`shell/ui/tree.tsx`, `onKeyDown`) : ↑ ↓ Début Fin pour passer d'une ligne
//! à l'autre, → déplie (ou entre dans) un dossier, ← le replie (ou remonte au parent), Entrée et
//! Espace activent. Logique pure, partagée par les arbres Fichiers et Changements.

/// Une ligne visible de l'arbre, vue du clavier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavRow {
    pub id: String,
    pub has_children: bool,
    pub expanded: bool,
    /// L'id du dossier parent (aucun à la racine).
    pub parent: Option<String>,
}

/// Une touche de l'arbre ; `None` pour les autres.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeKey {
    Down,
    Up,
    Home,
    End,
    Right,
    Left,
    Activate,
}

impl TreeKey {
    /// D'après le nom de touche de GPUI (`down`, `enter`, `space`…).
    pub fn parse(key: &str) -> Option<Self> {
        Some(match key {
            "down" => Self::Down,
            "up" => Self::Up,
            "home" => Self::Home,
            "end" => Self::End,
            "right" => Self::Right,
            "left" => Self::Left,
            "enter" | "space" => Self::Activate,
            _ => return None,
        })
    }
}

/// Ce que fait la touche, sur la ligne `current`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeMove {
    /// Le focus passe à cette ligne.
    Focus(usize),
    /// Déplier ou replier cette ligne.
    Toggle(usize),
    /// Activer cette ligne (ouvrir le fichier, basculer le dossier).
    Activate(usize),
    Nothing,
}

/// La ligne qui tient le focus : celle qui l'a eu, sinon la sélection, sinon la première.
pub fn current_row(rows: &[NavRow], focused: Option<&str>, selected: Option<&str>) -> Option<usize> {
    if rows.is_empty() {
        return None;
    }
    let find = |id: Option<&str>| id.and_then(|id| rows.iter().position(|r| r.id == id));
    find(focused).or_else(|| find(selected)).or(Some(0))
}

/// L'effet d'une touche sur la ligne `i`.
pub fn tree_key(rows: &[NavRow], i: usize, key: TreeKey) -> TreeMove {
    let Some(row) = rows.get(i) else { return TreeMove::Nothing };
    let last = rows.len() - 1;
    match key {
        TreeKey::Down => TreeMove::Focus((i + 1).min(last)),
        TreeKey::Up => TreeMove::Focus(i.saturating_sub(1)),
        TreeKey::Home => TreeMove::Focus(0),
        TreeKey::End => TreeMove::Focus(last),
        TreeKey::Right if row.has_children && !row.expanded => TreeMove::Toggle(i),
        TreeKey::Right if row.expanded && i < last => TreeMove::Focus(i + 1),
        TreeKey::Right => TreeMove::Nothing,
        TreeKey::Left if row.expanded => TreeMove::Toggle(i),
        TreeKey::Left => match row.parent.as_deref().and_then(|p| rows.iter().position(|r| r.id == p)) {
            Some(p) => TreeMove::Focus(p),
            None => TreeMove::Nothing,
        },
        TreeKey::Activate => TreeMove::Activate(i),
    }
}

/// Le parent d'un chemin relatif (`a/b/c` → `a/b`), aucun à la racine.
pub fn parent_path(path: &str) -> Option<String> {
    path.rsplit_once('/').map(|(p, _)| p.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, dir: bool, open: bool) -> NavRow {
        NavRow { id: id.into(), has_children: dir, expanded: open, parent: parent_path(id) }
    }

    #[test]
    fn fleches_et_bornes() {
        let rows = [row("src", true, true), row("src/a.rs", false, false), row("doc", true, false)];
        assert_eq!(tree_key(&rows, 0, TreeKey::Down), TreeMove::Focus(1));
        assert_eq!(tree_key(&rows, 2, TreeKey::Down), TreeMove::Focus(2));
        assert_eq!(tree_key(&rows, 0, TreeKey::Up), TreeMove::Focus(0));
        assert_eq!(tree_key(&rows, 1, TreeKey::Home), TreeMove::Focus(0));
        assert_eq!(tree_key(&rows, 0, TreeKey::End), TreeMove::Focus(2));
        // → : déplie un dossier fermé, entre dans un dossier ouvert, rien sur un fichier.
        assert_eq!(tree_key(&rows, 2, TreeKey::Right), TreeMove::Toggle(2));
        assert_eq!(tree_key(&rows, 0, TreeKey::Right), TreeMove::Focus(1));
        assert_eq!(tree_key(&rows, 1, TreeKey::Right), TreeMove::Nothing);
        // ← : replie un dossier ouvert, remonte au parent sinon.
        assert_eq!(tree_key(&rows, 0, TreeKey::Left), TreeMove::Toggle(0));
        assert_eq!(tree_key(&rows, 1, TreeKey::Left), TreeMove::Focus(0));
        assert_eq!(tree_key(&rows, 2, TreeKey::Left), TreeMove::Nothing);
        assert_eq!(tree_key(&rows, 1, TreeKey::Activate), TreeMove::Activate(1));
        assert_eq!(TreeKey::parse("space"), Some(TreeKey::Activate));
        assert_eq!(TreeKey::parse("a"), None);
    }

    #[test]
    fn ligne_courante() {
        let rows = [row("a", false, false), row("b", false, false)];
        assert_eq!(current_row(&rows, Some("b"), Some("a")), Some(1));
        assert_eq!(current_row(&rows, Some("x"), Some("a")), Some(0));
        assert_eq!(current_row(&rows, None, None), Some(0));
        assert_eq!(current_row(&[], None, None), None);
    }
}
