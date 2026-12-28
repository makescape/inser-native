//! Comment se présente le panneau Changements, pour toutes les sessions et d'un lancement à l'autre :
//! unifié ou côte à côte, retour à la ligne, espaces ignorés, arbre des fichiers, fichiers de test.
//! La portée n'en fait pas partie : chaque session s'ouvre sur ses propres changements.
//!
//! Store : [`DiffView`] (global), gardé sous [`DIFF_VIEW_KEY`].

use gpui_kit::{App, AppContext as _, Context, Entity, Global};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::files::compare::Layout;
use crate::persist::{Storage, storage};

pub const DIFF_VIEW_KEY: &str = "inser.agents.diff-view";

/// Largeur de l'arbre (px) : 40 % du panneau au départ, au plus 256 ; réglée, entre ces bornes.
pub const TREE_SHARE: f32 = 0.4;
pub const TREE_START_MAX: f32 = 256.0;
pub const TREE_MIN: f32 = 160.0;
pub const TREE_MAX: f32 = 560.0;
/// Ce que l'arbre laisse au moins à la liste (px).
pub const LIST_MIN: f32 = 160.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DiffPrefs {
    pub split: bool,
    pub wrap: bool,
    pub ignore_spaces: bool,
    pub tree: bool,
    /// `None` : la part de départ.
    pub tree_width: Option<f32>,
    pub hide_tests: bool,
}

impl Default for DiffPrefs {
    fn default() -> Self {
        Self { split: false, wrap: true, ignore_spaces: true, tree: false, tree_width: None, hide_tests: false }
    }
}

impl DiffPrefs {
    /// Relues du disque. Illisibles : celles du départ.
    pub fn parse(raw: &Value) -> Self {
        let mut prefs: Self = serde_json::from_value(raw.clone()).unwrap_or_default();
        prefs.tree_width = prefs.tree_width.filter(|w| w.is_finite()).map(|w| w.clamp(TREE_MIN, TREE_MAX));
        prefs
    }

    pub fn layout(&self) -> Layout {
        if self.split { Layout::Split } else { Layout::Unified }
    }

    /// La largeur de l'arbre dans un panneau de `panel` px, sans écraser la liste.
    pub fn tree_width_in(&self, panel: f32) -> f32 {
        let wanted = self.tree_width.unwrap_or_else(|| (panel * TREE_SHARE).min(TREE_START_MAX)).clamp(TREE_MIN, TREE_MAX);
        wanted.min((panel - LIST_MIN).max(TREE_MIN))
    }
}

pub struct DiffView {
    prefs: DiffPrefs,
    storage: Storage,
}

struct DiffViewGlobal(Entity<DiffView>);
impl Global for DiffViewGlobal {}

impl DiffView {
    pub fn load(storage: Storage) -> Self {
        Self { prefs: DiffPrefs::parse(&storage.get_json(DIFF_VIEW_KEY)), storage }
    }

    pub fn init(cx: &mut App) {
        if cx.try_global::<DiffViewGlobal>().is_none() {
            let storage = storage(cx);
            let view = cx.new(|_| Self::load(storage));
            cx.set_global(DiffViewGlobal(view));
        }
    }

    pub fn global(cx: &mut App) -> Entity<Self> {
        Self::init(cx);
        cx.global::<DiffViewGlobal>().0.clone()
    }

    pub fn prefs(&self) -> &DiffPrefs {
        &self.prefs
    }

    /// Change les préférences et les garde. Une écriture refusée ne vaut que pour ce lancement.
    pub fn change(&mut self, change: impl FnOnce(&mut DiffPrefs), cx: &mut Context<Self>) {
        let mut next = self.prefs.clone();
        change(&mut next);
        if next == self.prefs {
            return;
        }
        self.prefs = next;
        let _ = self.storage.set_json(DIFF_VIEW_KEY, &self.prefs);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn depart_et_relecture() {
        let start = DiffPrefs::default();
        assert_eq!((start.layout(), start.wrap, start.ignore_spaces, start.tree), (Layout::Unified, true, true, false));
        assert_eq!(DiffPrefs::parse(&Value::Null), start);
        assert_eq!(DiffPrefs::parse(&json!({"split": "oui"})), start);
        // Une clé absente (version antérieure) garde sa valeur de départ.
        let partial = DiffPrefs::parse(&json!({"split": true}));
        assert_eq!((partial.layout(), partial.wrap), (Layout::Split, true));
        assert_eq!(DiffPrefs::parse(&json!({"treeWidth": 9000.0})).tree_width, Some(TREE_MAX));
    }

    #[test]
    fn largeur_de_l_arbre() {
        let mut prefs = DiffPrefs::default();
        assert_eq!(prefs.tree_width_in(540.0), 216.0);
        assert_eq!(prefs.tree_width_in(1400.0), TREE_START_MAX);
        assert_eq!(prefs.tree_width_in(360.0), TREE_MIN);
        prefs.tree_width = Some(500.0);
        assert_eq!(prefs.tree_width_in(1400.0), 500.0);
        // La liste garde sa place, l'arbre son minimum.
        assert_eq!(prefs.tree_width_in(540.0), 380.0);
        assert_eq!(prefs.tree_width_in(200.0), TREE_MIN);
    }

    #[gpui_kit::test]
    fn gardees_d_un_lancement_a_l_autre(cx: &mut gpui_kit::TestAppContext) {
        let storage = Storage::memory();
        let view = cx.new(|_| DiffView::load(storage.clone()));
        view.update(cx, |v, cx| v.change(|p| (p.split, p.wrap, p.tree, p.tree_width) = (true, false, true, Some(300.0)), cx));
        let again = DiffView::load(storage.clone());
        assert_eq!(*again.prefs(), view.read_with(cx, |v, _| v.prefs().clone()));
        assert!(again.prefs().split && !again.prefs().wrap && again.prefs().ignore_spaces);
        // Disque refusé : le choix vaut pour ce lancement, l'ancien reste gardé.
        storage.set_failing(Some("plein"));
        view.update(cx, |v, cx| v.change(|p| p.split = false, cx));
        assert!(!view.read_with(cx, |v, _| v.prefs().split));
        assert!(DiffView::load(storage).prefs().split);
    }
}
