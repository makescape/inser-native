//! Variante de reprise (US06, FR-006) : modifier depuis un message choisi, avec ou sans les
//! fichiers de l'époque, dans une copie isolée qui référence sa source sans pouvoir la modifier.
//!
//! Logique pure : la frontière juste avant le message ([`Anchor`], la base pour le premier), les
//! tours affectés, les effets externes déjà produits (jamais annulés), l'état de fichiers attendu
//! pour chaque choix ([`FilesChoice`]) et ses écarts avec la source, puis la vérification séparée
//! du préfixe de fil et du contenu de la copie ([`verify`]). Le reçu ([`VariantRecord`]) est écrit
//! avant tout effet et ne contient aucun contenu de fichier : empreintes et chemins seulement.
//!
//! `harness_fork_task` peut désigner un point de fichiers, mais aucun hôte ne garantit la reprise
//! exacte du préfixe de fil ni la copie des fichiers non suivis : sur un hôte, l'action reste une
//! récupération du texte, sans effet sur la source. Le parcours complet se qualifie sur le double
//! strict en mémoire ([`double`]), servi seulement sous harness simulé.

use std::collections::{BTreeMap, BTreeSet};

use inser_core::i18n::tr;
use inser_core::tr_format;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::harness::{Block, Entry, Role};

pub mod double;

#[cfg(test)]
mod tests;

/// Déclencheur explicite du double de qualification, sous harness simulé seulement.
pub const MOCK_VARIANT_ENV: &str = "INSER_MOCK_VARIANT";
/// Valeur attendue du déclencheur.
pub const MOCK_VARIANT_VALUE: &str = "us06";

/// Le double de qualification est demandé (le harness simulé reste exigé à part).
pub fn double_requested() -> bool {
    std::env::var(MOCK_VARIANT_ENV).as_deref() == Ok(MOCK_VARIANT_VALUE)
}

/// Les fichiers de la variante.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FilesChoice {
    /// Les fichiers courants de la source, et les non suivis choisis.
    #[default]
    Keep,
    /// Les fichiers du point juste avant le message.
    FromPoint,
}

impl FilesChoice {
    pub fn label(self) -> &'static str {
        match self {
            Self::Keep => tr("Keep my files", "Conserver mes fichiers"),
            Self::FromPoint => tr("Start from this point’s files", "Repartir des fichiers de ce point"),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Keep => tr(
                "The variant gets a copy of your current files, including the untracked files you select.",
                "La variante reçoit une copie de tes fichiers actuels, y compris les fichiers non suivis choisis.",
            ),
            Self::FromPoint => tr(
                "The variant gets the files as they were just before this message. Your local changes stay in the source.",
                "La variante reçoit les fichiers tels qu’ils étaient juste avant ce message. Tes modifications locales restent dans la source.",
            ),
        }
    }
}

/// La frontière : juste avant le message choisi.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "turn")]
pub enum Anchor {
    /// Avant le premier message : le départ de la session.
    Base,
    /// La fin de ce tour.
    Turn(i64),
}

impl Anchor {
    /// La frontière avant le message du tour `turn`, `None` si ce message n'est pas dans le fil.
    pub fn before(turn: i64, order: &[(i64, String)]) -> Option<Anchor> {
        if !order.iter().any(|(t, _)| *t == turn) {
            return None;
        }
        Some(
            order
                .iter()
                .map(|(t, _)| *t)
                .filter(|t| *t < turn)
                .max()
                .map_or(Anchor::Base, Anchor::Turn),
        )
    }

    /// La clé du point de fichiers : 0 pour la base.
    pub fn key(self) -> i64 {
        match self {
            Self::Base => 0,
            Self::Turn(t) => t,
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Base => tr("the start of the session", "le départ de la session").into(),
            Self::Turn(t) => tr_format!("the end of turn {t}", "la fin du tour {t}"),
        }
    }
}

/// Les messages gardés : ceux d'avant la frontière.
pub fn prefix_of(order: &[(i64, String)], anchor: Anchor) -> Vec<(i64, String)> {
    order.iter().filter(|(t, _)| *t <= anchor.key()).cloned().collect()
}

/// Les messages affectés : le choisi et ceux qui le suivent (absents de la variante).
pub fn affected_of(order: &[(i64, String)], turn: i64) -> Vec<(i64, String)> {
    order.iter().filter(|(t, _)| *t >= turn).cloned().collect()
}

/// Un fichier du dossier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileItem {
    pub content: String,
    /// `false` : fichier non suivi.
    pub tracked: bool,
}

impl FileItem {
    pub fn tracked(content: impl Into<String>) -> Self {
        Self { content: content.into(), tracked: true }
    }

    pub fn untracked(content: impl Into<String>) -> Self {
        Self { content: content.into(), tracked: false }
    }
}

/// Un état de dossier, chemin par chemin.
pub type Tree = BTreeMap<String, FileItem>;

fn sha(value: &impl Serialize) -> String {
    crate::harness::mock::util::sha256_hex(serde_json::to_string(value).unwrap_or_default().as_bytes())
}

/// L'empreinte d'un état de dossier (chemins, suivi et contenus).
pub fn tree_digest(tree: &Tree) -> String {
    sha(tree)
}

/// L'empreinte d'un préfixe de fil (tours et textes, dans l'ordre).
pub fn prefix_digest(prefix: &[(i64, String)]) -> String {
    sha(&prefix)
}

pub fn point_missing() -> String {
    tr(
        "The file point just before this message isn’t available. Keep your files, or keep the draft only.",
        "Le point de fichiers juste avant ce message n’est pas disponible. Conserve tes fichiers, ou garde le brouillon seul.",
    )
    .into()
}

/// L'état de fichiers que la variante doit tenir.
pub fn expected_tree(
    choice: FilesChoice,
    current: &Tree,
    point: Option<&Tree>,
    untracked: &BTreeSet<String>,
) -> Result<Tree, String> {
    match choice {
        FilesChoice::Keep => Ok(current
            .iter()
            .filter(|(path, item)| item.tracked || untracked.contains(*path))
            .map(|(p, i)| (p.clone(), i.clone()))
            .collect()),
        FilesChoice::FromPoint => point.cloned().ok_or_else(point_missing),
    }
}

/// Ce qui différera entre la variante et les fichiers courants de la source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delta {
    /// Présent dans la variante, absent des fichiers courants.
    Added,
    /// Absent de la variante.
    Removed,
    /// Contenu différent.
    Modified,
    /// Fichier non suivi copié tel quel.
    UntrackedCopied,
    /// Fichier non suivi qui reste seulement dans la source.
    UntrackedLeft,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    pub path: String,
    pub delta: Delta,
}

impl FileDiff {
    pub fn describe(&self) -> String {
        let p = &self.path;
        match self.delta {
            Delta::Added => tr_format!("{p}: present in the variant only", "{p} : présent dans la variante seulement"),
            Delta::Removed => tr_format!("{p}: absent from the variant", "{p} : absent de la variante"),
            Delta::Modified => tr_format!("{p}: earlier version in the variant", "{p} : version antérieure dans la variante"),
            Delta::UntrackedCopied => tr_format!("{p}: untracked, copied", "{p} : non suivi, copié"),
            Delta::UntrackedLeft => tr_format!("{p}: untracked, stays in the source only", "{p} : non suivi, reste dans la source seulement"),
        }
    }
}

/// Les écarts entre les fichiers courants et l'état attendu de la variante (identiques omis,
/// sauf les non suivis copiés, dits explicitement).
pub fn file_diffs(current: &Tree, expected: &Tree) -> Vec<FileDiff> {
    let paths: BTreeSet<&String> = current.keys().chain(expected.keys()).collect();
    paths
        .into_iter()
        .filter_map(|path| {
            let delta = match (current.get(path), expected.get(path)) {
                (Some(c), None) if !c.tracked => Delta::UntrackedLeft,
                (Some(_), None) => Delta::Removed,
                (None, Some(_)) => Delta::Added,
                (Some(c), Some(e)) if c.content != e.content => Delta::Modified,
                (Some(c), Some(_)) if !c.tracked => Delta::UntrackedCopied,
                _ => return None,
            };
            Some(FileDiff { path: path.clone(), delta })
        })
        .collect()
}

/// Un écart entre la copie relue et l'attendu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mismatch {
    /// Le préfixe de fil n'a pas la longueur attendue.
    PrefixLength { expected: usize, found: usize },
    /// Le message de ce tour diffère.
    PrefixText(i64),
    Missing(String),
    Extra(String),
    Content(String),
    /// Un contrôle d'empreinte seul (après redémarrage, sans le détail en mémoire).
    Digest,
}

impl Mismatch {
    pub fn describe(&self) -> String {
        match self {
            Self::PrefixLength { expected, found } => tr_format!(
                "the thread keeps {found} messages instead of {expected}",
                "le fil garde {found} messages au lieu de {expected}"
            ),
            Self::PrefixText(t) => tr_format!("message {t} differs", "le message {t} diffère"),
            Self::Missing(p) => tr_format!("{p} is missing", "{p} manque"),
            Self::Extra(p) => tr_format!("{p} shouldn’t be there", "{p} ne devrait pas y être"),
            Self::Content(p) => tr_format!("{p} has other content", "{p} a un autre contenu"),
            Self::Digest => tr("the copy doesn’t match the recorded expectation", "la copie ne correspond pas à l’attendu enregistré").into(),
        }
    }
}

/// Compare la copie relue à l'attendu : préfixe d'abord, puis chaque fichier.
pub fn verify(expected_prefix: &[(i64, String)], expected: &Tree, prefix: &[(i64, String)], tree: &Tree) -> Vec<Mismatch> {
    let mut out = Vec::new();
    if expected_prefix.len() != prefix.len() {
        out.push(Mismatch::PrefixLength { expected: expected_prefix.len(), found: prefix.len() });
    }
    for (e, f) in expected_prefix.iter().zip(prefix) {
        if e != f {
            out.push(Mismatch::PrefixText(e.0));
        }
    }
    for (path, item) in expected {
        match tree.get(path) {
            None => out.push(Mismatch::Missing(path.clone())),
            Some(found) if found != item => out.push(Mismatch::Content(path.clone())),
            _ => {}
        }
    }
    out.extend(tree.keys().filter(|p| !expected.contains_key(*p)).map(|p| Mismatch::Extra(p.clone())));
    out
}

/// Le motif d'une copie non conforme.
pub fn mismatch_reason(mismatches: &[Mismatch]) -> String {
    let list = mismatches.iter().map(Mismatch::describe).collect::<Vec<_>>().join(" ; ");
    tr_format!(
        "The copy is incomplete: {list}. The variant stays unstarted; the source is unchanged.",
        "La copie est incomplète : {list}. La variante reste non démarrée ; la source est inchangée."
    )
}

/// Commandes qui publient hors du dossier (aucun retour arrière par la conversation).
const EXTERNAL: [&str; 8] = ["git push", "gh pr", "gh release", "gh issue", "npm publish", "cargo publish", "curl -x post", "deploy"];

/// Les effets externes vus dans les tours affectés : ils ne seront pas annulés.
pub fn external_effects(entries: &[Entry], affected: &[i64]) -> Vec<String> {
    let mut out = Vec::new();
    for e in entries.iter().filter(|e| e.turn.is_some_and(|t| affected.contains(&t))) {
        let turn = e.turn.unwrap_or_default();
        for block in &e.content {
            let Block::ToolUse { name, input, .. } = block else { continue };
            let command = ["command", "code", "cmd"]
                .iter()
                .find_map(|k| input.get(*k).and_then(Value::as_str))
                .unwrap_or_default();
            let lower = command.to_lowercase();
            let line = command.lines().next().unwrap_or_default().trim();
            if name.starts_with("mcp__") {
                out.push(tr_format!("Turn {turn}: external tool {name}", "Tour {turn} : outil externe {name}"));
            } else if EXTERNAL.iter().any(|p| lower.contains(p)) {
                out.push(tr_format!("Turn {turn}: {line}", "Tour {turn} : {line}"));
            }
        }
    }
    out.dedup();
    out
}

/// Ce que la variante ne défait pas, toujours dit.
pub fn external_notice() -> &'static str {
    tr(
        "Effects outside this folder (pushes, pull requests, messages, deployments) are never undone by a variant.",
        "Les effets hors de ce dossier (push, pull requests, messages, déploiements) ne sont jamais annulés par une variante.",
    )
}

/// Le refus sur un hôte qui ne garantit pas la reprise exacte.
pub fn host_refusal() -> String {
    tr(
        "Editing from an earlier message isn’t available with this harness: it doesn’t guarantee restoring the thread up to this message or copying untracked files. Nothing was changed. Its text is below, ready to reuse.",
        "Modifier depuis un message antérieur n’est pas disponible avec ce harness : il ne garantit ni la reprise du fil jusqu’à ce message ni la copie des fichiers non suivis. Rien n’a changé. Son texte est ci-dessous, prêt à servir.",
    )
    .into()
}

/// L'aperçu avant confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantPreview {
    pub source: String,
    pub turn: i64,
    pub text: String,
    pub anchor: Anchor,
    pub prefix: Vec<(i64, String)>,
    pub affected: Vec<(i64, String)>,
    pub external: Vec<String>,
    /// Les fichiers courants de la source.
    pub current: Tree,
    /// Les fichiers du point, s'il est disponible.
    pub point: Option<Tree>,
    pub choice: FilesChoice,
    /// Les non suivis choisis (Conserver mes fichiers).
    pub untracked: BTreeSet<String>,
    /// Change à chaque modification de l'aperçu : la confirmation doit porter celui affiché.
    pub token: u64,
    /// L'ordre des messages de la source à l'ouverture.
    pub order_digest: String,
}

impl VariantPreview {
    pub fn untracked_paths(&self) -> Vec<String> {
        self.current.iter().filter(|(_, i)| !i.tracked).map(|(p, _)| p.clone()).collect()
    }

    pub fn point_available(&self) -> bool {
        self.point.is_some()
    }

    pub fn expected(&self) -> Result<Tree, String> {
        expected_tree(self.choice, &self.current, self.point.as_ref(), &self.untracked)
    }

    pub fn diffs(&self) -> Vec<FileDiff> {
        self.expected().map(|e| file_diffs(&self.current, &e)).unwrap_or_default()
    }
}

/// Où en est une variante.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    /// Reçu écrit, copie demandée.
    Copying,
    /// Copie annoncée, pas encore vérifiée.
    Copied,
    /// Préfixe et fichiers vérifiés, brouillon prêt.
    Ready,
    /// Point manquant, copie incomplète, réponse perdue ou interruption : non démarrée.
    Incomplete,
    /// Seul le texte est gardé, sans variante.
    DraftOnly,
}

/// Le reçu d'une variante, gardé par profil avant tout effet. Aucun contenu de fichier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VariantRecord {
    pub v: u32,
    pub variant_id: String,
    pub source: String,
    pub turn: i64,
    pub anchor: Anchor,
    pub choice: FilesChoice,
    #[serde(default)]
    pub untracked: Vec<String>,
    pub text: String,
    pub prefix_digest: String,
    pub prefix_len: usize,
    pub tree_digest: String,
    pub phase: Phase,
    #[serde(default)]
    pub reason: Option<String>,
}

impl VariantRecord {
    /// Pas encore vérifiée ni réduite au brouillon : à reprendre.
    pub fn unsettled(&self) -> bool {
        !matches!(self.phase, Phase::Ready | Phase::DraftOnly)
    }
}

/// Reçus gardés au plus par profil (les plus anciens réglés partent d'abord).
pub const MAX_RECORDS: usize = 32;

/// La clé des reçus du profil.
pub fn records_key(profile: &str) -> String {
    format!("inser.agents.variants.{profile}")
}

/// Les reçus lisibles d'une valeur gardée ; le reste est ignoré.
pub fn parse_records(value: &Value) -> Vec<VariantRecord> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|v| serde_json::from_value::<VariantRecord>(v.clone()).ok())
                .filter(|r| r.v == 1 && crate::harness::is_task_id(&r.variant_id))
                .collect()
        })
        .unwrap_or_default()
}

/// Ajoute ou remplace `record`, en gardant les reçus non réglés.
pub fn upsert_record(list: &mut Vec<VariantRecord>, record: VariantRecord) {
    list.retain(|r| r.variant_id != record.variant_id);
    list.push(record);
    while list.len() > MAX_RECORDS {
        match list.iter().position(|r| !r.unsettled()) {
            Some(i) => {
                list.remove(i);
            }
            None => break,
        }
    }
}

/// Un reçu relu au redémarrage : une variante interrompue devient à reprendre.
pub fn restored(mut record: VariantRecord) -> VariantRecord {
    if matches!(record.phase, Phase::Copying | Phase::Copied) {
        record.phase = Phase::Incomplete;
        record.reason = Some(interrupted());
    }
    record
}

pub fn interrupted() -> String {
    tr(
        "The variant was interrupted before it was checked. Nothing was sent; the source is unchanged. Resume the copy to check it, or keep the draft only.",
        "La variante a été interrompue avant sa vérification. Rien n’est parti ; la source est inchangée. Reprends la copie pour la vérifier, ou garde le brouillon seul.",
    )
    .into()
}

/// Le premier texte non vide de chaque message de l'utilisateur, par tour (comme le fil).
pub fn user_order(entries: &[Entry]) -> Vec<(i64, String)> {
    entries
        .iter()
        .filter(|e| e.role == Role::User)
        .filter_map(|e| {
            let text = e.content.iter().filter_map(Block::message_text).find(|t| !t.trim().is_empty())?;
            Some((e.turn?, text.to_string()))
        })
        .collect()
}
