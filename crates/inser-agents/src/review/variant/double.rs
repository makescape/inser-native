//! Double strict en mémoire de la variante de reprise (US06) : la seule qualification du parcours
//! complet, puisqu'aucun hôte ne garantit la reprise du préfixe de fil ni la copie des fichiers
//! non suivis. Aucun fichier, aucune commande Git, aucune session réelle : tout vit ici.
//!
//! Servi seulement si le client en service est le harness simulé (jamais sur un hôte réel), et
//! seulement s'il est installé par un test ([`install_for_tests`], builds de débogage) ou demandé
//! par `INSER_MOCK_VARIANT=us06` ([`activate_from_env`]).
//!
//! Strict : une variante n'est créée qu'une fois (identifiant déjà pris refusé), une réparation
//! exige la variante, un point absent est refusé, la source n'est jamais écrite. Des pannes se
//! programment une par appel ([`Fault`]) : refus, réponse perdue après copie, copie partielle,
//! espace insuffisant, préfixe ou contenu faux, retard.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

use gpui_kit::{App, Global};
use parking_lot::Mutex;

use super::{Anchor, FileItem, FilesChoice, Tree, expected_tree, prefix_of};
use crate::harness::current_harness_client;

/// Une session source tenue par le double.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub messages: Vec<(i64, String)>,
    /// Les points de fichiers par tour clos (0 : la base).
    pub points: BTreeMap<i64, Tree>,
    /// Les fichiers courants (non suivis compris).
    pub current: Tree,
}

/// Une variante créée par le double.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    pub source: String,
    pub prefix: Vec<(i64, String)>,
    pub tree: Tree,
}

/// Une panne programmée pour le prochain appel de copie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// Refus net, rien n'est créé.
    Refuse(String),
    /// La copie est faite, la réponse se perd.
    LoseAnswer,
    /// Les non suivis manquent, la réponse dit « fait ».
    Partial,
    /// Copie partielle puis refus « plus d'espace ».
    NoSpace,
    /// Un message de trop dans le préfixe.
    WrongPrefix,
    /// Un fichier suivi au mauvais contenu.
    AlterContent,
    /// La réponse arrive après ce délai (ms).
    Delay(u64),
}

#[derive(Debug, Default)]
struct Inner {
    sources: HashMap<String, Source>,
    copies: HashMap<String, Copy>,
    faults: VecDeque<Fault>,
    calls: Vec<String>,
}

/// Le double, partagé entre ses clones.
#[derive(Debug, Clone, Default)]
pub struct VariantDouble(Arc<Mutex<Inner>>);

/// Le chemin dont les deux états sont comparés.
pub const US06_FILE: &str = "src/filtre.rs";
/// Le fichier non suivi de la recette.
pub const US06_UNTRACKED: &str = "notes-locales.txt";

/// Le point de la recette au tour `turn` (0 : base) : `src/filtre.rs` absent à la base, état A
/// après le tour 1, état B ensuite.
pub fn us06_point(turn: i64) -> Tree {
    let mut tree = Tree::new();
    tree.insert("README.md".into(), FileItem::tracked("# Projet de recette\n"));
    match turn {
        0 => {}
        1 => {
            tree.insert(US06_FILE.into(), FileItem::tracked("pub fn filtre() -> bool { false } // état A\n"));
        }
        _ => {
            tree.insert(US06_FILE.into(), FileItem::tracked("pub fn filtre() -> bool { true } // état B\n"));
        }
    }
    tree
}

/// Les fichiers courants de la recette après `last` tours : le dernier point et un non suivi.
pub fn us06_current(last: i64) -> Tree {
    let mut tree = us06_point(last);
    tree.insert(US06_UNTRACKED.into(), FileItem::untracked("Notes locales jamais suivies.\n"));
    tree
}

impl VariantDouble {
    pub fn new() -> Self {
        Self::default()
    }

    /// Pose une source (remplace une source de même identifiant ; les copies restent).
    pub fn seed(&self, task_id: &str, source: Source) {
        self.0.lock().sources.insert(task_id.to_string(), source);
    }

    /// La recette US06 pour `task_id`, si la source est encore inconnue : un point par tour,
    /// deux états de `src/filtre.rs` et un fichier non suivi.
    pub fn seed_us06(&self, task_id: &str, messages: &[(i64, String)]) {
        let mut inner = self.0.lock();
        if inner.sources.contains_key(task_id) {
            return;
        }
        let last = messages.iter().map(|(t, _)| *t).max().unwrap_or(0);
        let points = (0..=last).map(|t| (t, us06_point(t))).collect();
        inner.sources.insert(
            task_id.to_string(),
            Source { messages: messages.to_vec(), points, current: us06_current(last) },
        );
    }

    /// Le fil de la source tel que le journal le montre (les fichiers ne bougent pas).
    pub fn sync_messages(&self, task_id: &str, messages: &[(i64, String)]) {
        if let Some(source) = self.0.lock().sources.get_mut(task_id) {
            source.messages = messages.to_vec();
        }
    }

    pub fn source(&self, task_id: &str) -> Option<Source> {
        self.0.lock().sources.get(task_id).cloned()
    }

    /// Retire un point (recette du repli explicite).
    pub fn remove_point(&self, task_id: &str, turn: i64) {
        if let Some(source) = self.0.lock().sources.get_mut(task_id) {
            source.points.remove(&turn);
        }
    }

    pub fn push_fault(&self, fault: Fault) {
        self.0.lock().faults.push_back(fault);
    }

    /// Le retard programmé pour la prochaine copie, retiré de la file.
    pub fn take_delay(&self) -> Option<u64> {
        let mut inner = self.0.lock();
        match inner.faults.front() {
            Some(Fault::Delay(ms)) => {
                let ms = *ms;
                inner.faults.pop_front();
                Some(ms)
            }
            _ => None,
        }
    }

    pub fn copy_of(&self, variant_id: &str) -> Option<Copy> {
        self.0.lock().copies.get(variant_id).cloned()
    }

    pub fn copies(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.0.lock().copies.keys().cloned().collect();
        ids.sort();
        ids
    }

    /// Les appels reçus, dans l'ordre (`create:<id>`, `repair:<id>`, `read:<id>`).
    pub fn calls(&self) -> Vec<String> {
        self.0.lock().calls.clone()
    }

    fn build(
        inner: &Inner,
        source_id: &str,
        anchor: Anchor,
        choice: FilesChoice,
        untracked: &BTreeSet<String>,
    ) -> Result<Copy, String> {
        let source = inner.sources.get(source_id).ok_or_else(|| format!("unknown source {source_id}"))?;
        let point = source.points.get(&anchor.key());
        if point.is_none() && choice == FilesChoice::FromPoint {
            return Err(format!("no file point for {}", anchor.key()));
        }
        let tree = expected_tree(choice, &source.current, point, untracked)?;
        Ok(Copy { source: source_id.to_string(), prefix: prefix_of(&source.messages, anchor), tree })
    }

    /// Applique la panne programmée ; rend la copie à écrire (ou rien) et la réponse.
    fn faulty(inner: &mut Inner, source_id: &str, mut copy: Copy) -> (Option<Copy>, Result<(), String>) {
        match inner.faults.pop_front() {
            None | Some(Fault::Delay(_)) => (Some(copy), Ok(())),
            Some(Fault::Refuse(reason)) => (None, Err(reason)),
            Some(Fault::LoseAnswer) => (Some(copy), Err("connection lost".into())),
            Some(Fault::Partial) => {
                copy.tree.retain(|_, i| i.tracked);
                (Some(copy), Ok(()))
            }
            Some(Fault::NoSpace) => {
                copy.tree.retain(|_, i| i.tracked);
                if let Some(last) = copy.tree.keys().last().cloned() {
                    copy.tree.remove(&last);
                }
                (Some(copy), Err("no space left on device".into()))
            }
            Some(Fault::WrongPrefix) => {
                if let Some(next) = inner
                    .sources
                    .get(source_id)
                    .and_then(|s| s.messages.iter().find(|(t, _)| !copy.prefix.iter().any(|(p, _)| p == t)).cloned())
                {
                    copy.prefix.push(next);
                }
                (Some(copy), Ok(()))
            }
            Some(Fault::AlterContent) => {
                if let Some(item) = copy.tree.values_mut().find(|i| i.tracked) {
                    item.content.push_str("// altéré\n");
                }
                (Some(copy), Ok(()))
            }
        }
    }

    /// Crée la variante `variant_id` depuis `source_id`. Refusé si l'identifiant existe déjà.
    pub fn create(
        &self,
        source_id: &str,
        variant_id: &str,
        anchor: Anchor,
        choice: FilesChoice,
        untracked: &BTreeSet<String>,
    ) -> Result<(), String> {
        let mut inner = self.0.lock();
        inner.calls.push(format!("create:{variant_id}"));
        if inner.copies.contains_key(variant_id) || inner.sources.contains_key(variant_id) {
            return Err(format!("variant {variant_id} already exists"));
        }
        let copy = Self::build(&inner, source_id, anchor, choice, untracked)?;
        let (written, answer) = Self::faulty(&mut inner, source_id, copy);
        if let Some(copy) = written {
            inner.copies.insert(variant_id.to_string(), copy);
        }
        answer
    }

    /// Complète la variante `variant_id` (jamais la source). Refusé si elle n'existe pas.
    pub fn repair(
        &self,
        source_id: &str,
        variant_id: &str,
        anchor: Anchor,
        choice: FilesChoice,
        untracked: &BTreeSet<String>,
    ) -> Result<(), String> {
        let mut inner = self.0.lock();
        inner.calls.push(format!("repair:{variant_id}"));
        if inner.copies.get(variant_id).is_none_or(|c| c.source != source_id) {
            return Err(format!("variant {variant_id} doesn’t exist"));
        }
        let copy = Self::build(&inner, source_id, anchor, choice, untracked)?;
        let (written, answer) = Self::faulty(&mut inner, source_id, copy);
        if let Some(copy) = written {
            inner.copies.insert(variant_id.to_string(), copy);
        }
        answer
    }

    /// Relit la variante telle que le double la tient.
    pub fn read(&self, variant_id: &str) -> Result<Copy, String> {
        let mut inner = self.0.lock();
        inner.calls.push(format!("read:{variant_id}"));
        inner.copies.get(variant_id).cloned().ok_or_else(|| format!("variant {variant_id} doesn’t exist"))
    }
}

struct VariantDoubleGlobal(VariantDouble);

impl Global for VariantDoubleGlobal {}

/// Le client en service est le harness simulé, jamais un hôte réel.
fn simulated(cx: &App) -> bool {
    current_harness_client(cx).is_some_and(|c| !c.is_real() && c.mock().is_some())
}

/// Installe le double pour un test (builds de débogage, harness simulé seulement). Rend `false`
/// sans rien poser ailleurs.
pub fn install_for_tests(cx: &mut App, double: VariantDouble) -> bool {
    if !cfg!(debug_assertions) || !simulated(cx) {
        return false;
    }
    cx.set_global(VariantDoubleGlobal(double));
    true
}

/// Pose le double si `INSER_MOCK_VARIANT=us06` et si le harness est simulé (recette native).
pub fn activate_from_env(cx: &mut App) {
    if super::double_requested() && simulated(cx) && cx.try_global::<VariantDoubleGlobal>().is_none() {
        cx.set_global(VariantDoubleGlobal(VariantDouble::new()));
    }
}

/// Le double de qualification en service : jamais sur un hôte réel.
pub fn qualified_double(cx: &App) -> Option<VariantDouble> {
    if !simulated(cx) {
        return None;
    }
    cx.try_global::<VariantDoubleGlobal>().map(|g| g.0.clone())
}
