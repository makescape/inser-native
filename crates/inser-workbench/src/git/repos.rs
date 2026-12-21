//! Dépôts Git de toutes les racines (features/git/repos.ts) et logique pure de la vue
//! (sections, teintes, lettres, libellé de branche). Testable seul.

use std::collections::{HashMap, HashSet};

use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_core::commands::MachineLease;
use inser_core::git::{FileStatus, PushProbe, PushTarget};
use inser_core::git::porcelain::{BranchInfo, EntryKind, StatusEntry};
use inser_ui::workspace::{FileKey, FolderId};

use crate::paths::{is_inside, parent_path, root_depth};

/// Dépôt découvert dans une racine, sur la machine de celle-ci.
#[derive(Clone, Debug, PartialEq)]
pub struct GitRepo {
    pub root: String,
    pub name: String,
    pub machine: String,
    pub folder_id: FolderId,
}

impl GitRepo {
    /// Identité du dépôt : (machine, racine).
    pub fn key(&self) -> FileKey {
        FileKey { machine: self.machine.clone(), path: self.root.clone() }
    }
}

/// Dépôt à sélectionner : le courant s'il existe encore ; sinon celui du fichier actif
/// (le plus profond qui le contient) ; sinon le premier.
pub fn default_repo(repos: &[GitRepo], current: Option<&FileKey>, active: Option<&FileKey>) -> Option<FileKey> {
    if let Some(c) = current
        && repos.iter().any(|r| &r.key() == c)
    {
        return Some(c.clone());
    }
    if let Some(a) = active {
        let owner = repos
            .iter()
            .filter(|r| r.machine == a.machine && is_inside(&r.root, &a.path))
            .max_by_key(|r| root_depth(&r.root));
        if let Some(o) = owner {
            return Some(o.key());
        }
    }
    repos.first().map(|r| r.key())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiscoveryPhase {
    Loading,
    Repos,
    NotRepo,
    Missing,
    Error,
}

/// Découverte d'une racine. `repos` : ses dépôts une fois trouvés.
#[derive(Clone, Debug, PartialEq)]
pub struct FolderDiscovery {
    pub phase: DiscoveryPhase,
    pub message: Option<String>,
    pub repos: Vec<GitRepo>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GitPhase {
    #[default]
    Idle,
    Loading,
    Ready,
    NotRepo,
    Missing,
    Error,
}

/// Phase de la vue Git, toutes racines confondues. Avec au moins un dépôt, elle suit
/// le dépôt sélectionné (`(chargé, erreur)`) ; sans dépôt, la découverte des racines.
pub fn view_phase(discoveries: &[&FolderDiscovery], selected: Option<(bool, Option<&str>)>) -> (GitPhase, Option<String>) {
    if discoveries.is_empty() {
        return (GitPhase::Idle, None);
    }
    if let Some((loaded, error)) = selected {
        if let Some(e) = error {
            return (GitPhase::Error, Some(e.to_string()));
        }
        return (if loaded { GitPhase::Ready } else { GitPhase::Loading }, None);
    }
    if discoveries.iter().any(|d| d.phase == DiscoveryPhase::Loading) {
        return (GitPhase::Loading, None);
    }
    if discoveries.iter().any(|d| d.phase == DiscoveryPhase::Missing) {
        return (GitPhase::Missing, None);
    }
    if let Some(failed) = discoveries.iter().find(|d| d.phase == DiscoveryPhase::Error) {
        return (GitPhase::Error, failed.message.clone());
    }
    (GitPhase::NotRepo, None)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Conflicted,
    Staged,
    Unstaged,
    Untracked,
}

impl Section {
    pub const ALL: [Section; 4] = [Self::Conflicted, Self::Staged, Self::Unstaged, Self::Untracked];

    pub fn title(self) -> &'static str {
        match self {
            Self::Conflicted => tr("Conflicts", "Conflits"),
            Self::Staged => tr("Staged changes", "Modifications indexées"),
            Self::Unstaged => tr("Changes", "Modifications"),
            Self::Untracked => tr("Untracked", "Non suivis"),
        }
    }
}

impl Section {
    /// Section du contrat `OpenDiff`.
    pub fn contract(self) -> inser_ui::actions::GitSection {
        use inser_ui::actions::GitSection;
        match self {
            Self::Conflicted => GitSection::Conflicted,
            Self::Staged => GitSection::Staged,
            Self::Unstaged => GitSection::Unstaged,
            Self::Untracked => GitSection::Untracked,
        }
    }
}

/// Diff d'une entrée d'une section (git/store.ts : `openDiff(entry, section)`) : côté HEAD
/// vide pour un ajout indexé, ancien chemin d'un renommage, côté modifié vide pour une
/// suppression.
pub fn diff_action(file: FileKey, repo: &str, entry: &StatusEntry, section: Section) -> inser_ui::actions::OpenDiff {
    let staged = section == Section::Staged;
    let (added, deleted, orig_path) = if staged {
        (entry.index == 'A', entry.index == 'D', entry.orig_path.clone())
    } else {
        (false, entry.worktree == 'D', None)
    };
    inser_ui::actions::OpenDiff {
        file,
        staged,
        section: Some(section.contract()),
        repo: Some(repo.to_string()),
        orig_path,
        added,
        deleted,
    }
}

/// Teinte d'un fichier : un token `git_*` par valeur.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Modified,
    Added,
    Untracked,
    Deleted,
    Conflict,
    Ignored,
}

impl Tone {
    fn rank(self) -> u8 {
        match self {
            Self::Ignored => 0,
            Self::Untracked => 1,
            Self::Added => 2,
            Self::Deleted => 3,
            Self::Modified => 4,
            Self::Conflict => 5,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Modified => tr("modified", "modifié"),
            Self::Added => tr("added", "ajouté"),
            Self::Untracked => tr("untracked", "non suivi"),
            Self::Deleted => tr("deleted", "supprimé"),
            Self::Conflict => tr("conflicted", "en conflit"),
            Self::Ignored => tr("ignored", "ignoré"),
        }
    }

    pub fn color(self, t: &inser_ui::Tokens) -> gpui_kit::Rgba {
        match self {
            Self::Modified => t.git_modified,
            Self::Added => t.git_added,
            Self::Untracked => t.git_untracked,
            Self::Deleted => t.git_deleted,
            Self::Conflict => t.git_conflict,
            Self::Ignored => t.git_ignored,
        }
    }
}

/// Entrées d'un état, par section.
#[derive(Clone, Debug, Default)]
pub struct Groups {
    pub conflicted: Vec<FileStatus>,
    pub staged: Vec<FileStatus>,
    pub unstaged: Vec<FileStatus>,
    pub untracked: Vec<FileStatus>,
}

impl Groups {
    pub fn get(&self, section: Section) -> &[FileStatus] {
        match section {
            Section::Conflicted => &self.conflicted,
            Section::Staged => &self.staged,
            Section::Unstaged => &self.unstaged,
            Section::Untracked => &self.untracked,
        }
    }

    /// Fichiers différents de HEAD, toutes sections confondues.
    pub fn changed_count(&self) -> usize {
        Section::ALL.iter().flat_map(|s| self.get(*s)).map(|e| e.entry.path.as_str()).collect::<HashSet<_>>().len()
    }
}

fn is_tracked(e: &FileStatus) -> bool {
    matches!(e.entry.kind, EntryKind::Changed | EntryKind::Renamed | EntryKind::Copied)
}

pub fn groups_of(entries: &[FileStatus]) -> Groups {
    let mut g = Groups::default();
    for e in entries {
        match e.entry.kind {
            EntryKind::Unmerged => g.conflicted.push(e.clone()),
            EntryKind::Untracked => g.untracked.push(e.clone()),
            _ if is_tracked(e) => {
                if e.entry.index != '.' {
                    g.staged.push(e.clone());
                }
                if e.entry.worktree != '.' {
                    g.unstaged.push(e.clone());
                }
            }
            _ => {}
        }
    }
    g
}

pub fn tone_of(e: &FileStatus) -> Tone {
    match e.entry.kind {
        EntryKind::Unmerged => Tone::Conflict,
        EntryKind::Untracked => Tone::Untracked,
        EntryKind::Ignored => Tone::Ignored,
        EntryKind::Renamed | EntryKind::Copied => Tone::Added,
        _ if e.entry.index == 'A' => Tone::Added,
        _ if e.entry.index == 'D' || e.entry.worktree == 'D' => Tone::Deleted,
        _ => Tone::Modified,
    }
}

/// Teinte d'une lettre d'état (M, A, D…).
pub fn letter_tone(letter: char) -> Tone {
    match letter {
        'A' | 'R' | 'C' => Tone::Added,
        'D' => Tone::Deleted,
        _ => Tone::Modified,
    }
}

/// Lettre affichée pour une entrée dans une section.
pub fn letter_of(e: &FileStatus, section: Section) -> char {
    match section {
        Section::Conflicted => '!',
        Section::Untracked => 'U',
        Section::Staged => e.entry.index,
        Section::Unstaged => e.entry.worktree,
    }
}

pub fn letter_label(letter: char) -> String {
    match letter {
        'M' => tr("modified", "modifié").into(),
        'A' => tr("added", "ajouté").into(),
        'D' => tr("deleted", "supprimé").into(),
        'R' => tr("renamed", "renommé").into(),
        'C' => tr("copied", "copié").into(),
        'T' => tr("type changed", "type modifié").into(),
        'U' => tr("untracked", "non suivi").into(),
        '!' => tr("conflicted", "en conflit").into(),
        other => other.to_string(),
    }
}

/// Teinte d'une ligne de la vue.
pub fn row_tone(e: &FileStatus, section: Section) -> Tone {
    match section {
        Section::Conflicted => Tone::Conflict,
        Section::Untracked => Tone::Untracked,
        _ => letter_tone(letter_of(e, section)),
    }
}

/// Nom affichable de la branche courante.
pub fn branch_label(branch: &BranchInfo) -> String {
    match (&branch.head, &branch.oid) {
        (Some(h), _) => h.clone(),
        (None, Some(oid)) => tr_format!("Detached HEAD ({})", "HEAD détachée ({})", oid.chars().take(7).collect::<String>()),
        (None, None) => tr("Detached HEAD", "HEAD détachée").into(),
    }
}

/// « ↑2 ↓1 », ou rien sans amont ni écart.
pub fn sync_label(branch: &BranchInfo) -> String {
    if branch.upstream.is_none() || (branch.ahead == 0 && branch.behind == 0) {
        return String::new();
    }
    let mut s = String::new();
    if branch.ahead > 0 {
        s.push_str(&format!("↑{}", branch.ahead));
    }
    if branch.ahead > 0 && branch.behind > 0 {
        s.push(' ');
    }
    if branch.behind > 0 {
        s.push_str(&format!("↓{}", branch.behind));
    }
    s
}

/// Un nom de fichier peut contenir des retours à la ligne. Les rendre visibles
/// pour que le nom ne se confonde pas avec les autres lignes de la confirmation.
fn confirmation_path(path: &str) -> String {
    if path.chars().any(char::is_control) { path.escape_debug().to_string() } else { path.to_owned() }
}

/// Laisser le nom du dépôt visible en tête, même si le chemin complet défile.
pub fn discard_location(message: &str, root: &str, alias: Option<&str>) -> String {
    let host = match alias {
        Some(alias) => format!("SSH · {}", confirmation_path(alias)),
        None => tr("Local", "Local").to_owned(),
    };
    let name = confirmation_path(crate::paths::base_name(root));
    format!("{name} · {host}\n{message}\n\n{}", confirmation_path(root))
}

/// Message de confirmation d'abandon et bouton. Garder le chemin relatif complet
/// pour distinguer deux fichiers de même nom dans le dépôt.
pub fn discard_prompt(entries: &[FileStatus]) -> (String, &'static str) {
    let untracked = entries.iter().filter(|e| e.entry.kind == EntryKind::Untracked).count();
    let single = entries.len() == 1;
    let name = if single {
        tr_format!("“{}”", "« {} »", confirmation_path(&entries[0].entry.path))
    } else {
        tr_format!("{} files", "{} fichiers", entries.len())
    };
    let message = if single && untracked > 0 {
        tr_format!(
            "Delete {name}? This file is untracked and will be permanently deleted.",
            "Supprimer {name} ? Ce fichier n'est pas suivi par Git : il sera définitivement supprimé."
        )
    } else if untracked > 0 {
        tr_format!(
            "Discard changes to {name}? Untracked files will be permanently deleted.",
            "Abandonner les modifications de {name} ? Les fichiers non suivis seront définitivement supprimés."
        )
    } else {
        tr_format!("Discard changes to {name}? All changes will be lost.", "Abandonner les modifications de {name} ? Elles seront définitivement perdues.")
    };
    (message, if untracked > 0 { tr("Delete", "Supprimer") } else { tr("Discard", "Abandonner") })
}

/// Dépôt visé par une opération confirmée (abandon, publication) : machine, racine,
/// racine montée et génération. La génération change chaque fois que le dépôt réapparaît
/// dans la liste (racine démontée puis remontée, machine déconnectée puis reconnectée) :
/// un dépôt homonyme apparu entre la confirmation et l'exécution n'est pas le même.
/// `lease` : bail de la machine pris à la lecture de l'état affiché (`None` tant qu'il
/// n'a pas été lu) ; l'action passe par lui, jamais par une connexion rouverte depuis.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoTarget {
    pub machine: String,
    pub root: String,
    pub folder_id: FolderId,
    pub generation: u64,
    pub lease: Option<MachineLease>,
}

impl RepoTarget {
    pub fn key(&self) -> FileKey {
        FileKey { machine: self.machine.clone(), path: self.root.clone() }
    }

    fn name(&self) -> &str {
        crate::paths::base_name(&self.root)
    }
}

/// Générations des dépôts listés : un dépôt absent perd la sienne, un dépôt qui
/// (ré)apparaît en prend une nouvelle, les autres gardent la leur.
pub fn assign_generations(generations: &mut HashMap<(FileKey, FolderId), u64>, next: &mut u64, repos: &[GitRepo]) {
    let listed: HashSet<(FileKey, FolderId)> = repos.iter().map(|r| (r.key(), r.folder_id)).collect();
    generations.retain(|k, _| listed.contains(k));
    for r in repos {
        generations.entry((r.key(), r.folder_id)).or_insert_with(|| {
            *next += 1;
            *next
        });
    }
}

/// Le dépôt confirmé est-il toujours celui qui est là (`current` : le dépôt de même
/// machine, racine et racine montée, s'il existe encore) ?
pub fn check_target(target: &RepoTarget, current: Option<&RepoTarget>) -> Result<(), String> {
    let name = target.name();
    match current {
        None => Err(tr_format!(
            "The repository “{name}” is no longer available (disconnected or closed). Nothing was changed.",
            "Le dépôt « {name} » n'est plus disponible (déconnecté ou fermé). Rien n'a été modifié."
        )),
        Some(c) if c != target => Err(tr_format!(
            "The repository “{name}” was reopened since you confirmed. Nothing was changed.",
            "Le dépôt « {name} » a été rouvert depuis votre confirmation. Rien n'a été modifié."
        )),
        Some(_) => Ok(()),
    }
}

/// L'entrée peut-elle être abandonnée ? Un fichier non suivi, ou suivi et modifié dans la
/// copie de travail ; jamais un dossier (dépôt imbriqué `x/`), un conflit ni un ignoré.
/// inser-core applique la même règle avant d'agir.
pub fn can_discard(e: &FileStatus) -> bool {
    let entry = &e.entry;
    !entry.path.is_empty()
        && !entry.path.ends_with('/')
        && match entry.kind {
            EntryKind::Untracked => true,
            EntryKind::Changed | EntryKind::Renamed | EntryKind::Copied => entry.worktree != '.',
            _ => false,
        }
}

/// Abandon confirmé encore valable : même dépôt, et chaque fichier toujours exactement
/// dans son état lu (type, codes X et Y, chemin d'origine) sous la racine, sans dossier
/// apparu à sa place. Le contenu est comparé par inser-core (`git::discard_guarded`).
pub fn check_discard(
    target: &RepoTarget,
    current: Option<&RepoTarget>,
    status: Option<&inser_core::git::GitStatus>,
    entries: &[FileStatus],
) -> Result<(), String> {
    check_target(target, current)?;
    let name = target.name();
    let Some(status) = status.filter(|_| target.lease.is_some()) else {
        return Err(tr_format!(
            "The state of “{name}” is not known yet. Nothing was changed.",
            "L'état de « {name} » n'est pas encore connu. Rien n'a été modifié."
        ));
    };
    for e in entries {
        let still = status.entries.iter().any(|s| s.entry == e.entry && s.abs_path == e.abs_path);
        let below = format!("{}/", e.entry.path);
        let folder = status.entries.iter().any(|s| s.entry.path.starts_with(&below));
        if !can_discard(e) || !still || folder || !is_inside(&target.root, &e.abs_path) {
            // Chemin relatif entier : deux fichiers homonymes ne se confondent pas.
            let file = &e.entry.path;
            return Err(tr_format!(
                "“{file}” changed since you confirmed. Nothing was changed.",
                "« {file} » a changé depuis votre confirmation. Rien n'a été modifié."
            ));
        }
    }
    Ok(())
}

/// Abandon en attente : dépôt et entrées affichés au clic, puis plan préparé par
/// inser-core (état, version de l'index et copie de travail retenus). La confirmation
/// n'est proposée qu'une fois le plan prêt : ce que l'utilisateur confirme est déjà
/// retenu, jamais un état lu après sa réponse. `P` : le plan (`git::DiscardPlan`).
#[derive(Debug)]
struct PendingDiscard<P> {
    seq: u64,
    target: RepoTarget,
    entries: Vec<FileStatus>,
    /// `None` : préparation en cours, aucune confirmation acceptée.
    plan: Option<P>,
}

/// Un seul abandon à la fois (la confirmation est modale).
#[derive(Debug)]
pub struct DiscardQueue<P> {
    seq: u64,
    pending: Option<PendingDiscard<P>>,
}

impl<P> Default for DiscardQueue<P> {
    fn default() -> Self {
        Self { seq: 0, pending: None }
    }
}

impl<P> DiscardQueue<P> {
    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Une préparation est-elle en cours (fichiers en lecture, confirmation pas encore proposée) ?
    pub fn preparing(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.plan.is_none())
    }

    /// Clic sur « Abandonner » : rend le numéro de la préparation. Refusé (`None`) tant
    /// qu'une autre est en cours ; une confirmation restée ouverte est remplacée (sa
    /// réponse ne vaudra plus rien).
    pub fn begin(&mut self, target: RepoTarget, entries: Vec<FileStatus>) -> Option<u64> {
        if self.preparing() {
            return None;
        }
        self.seq += 1;
        self.pending = Some(PendingDiscard { seq: self.seq, target, entries, plan: None });
        Some(self.seq)
    }

    /// Plan de la préparation `seq` prêt : vrai s'il faut maintenant proposer la confirmation.
    pub fn ready(&mut self, seq: u64, plan: P) -> bool {
        match self.pending.as_mut() {
            Some(p) if p.seq == seq && p.plan.is_none() => {
                p.plan = Some(plan);
                true
            }
            _ => false,
        }
    }

    /// Préparation `seq` échouée ou devenue sans objet : vrai si elle était en cours.
    pub fn abort(&mut self, seq: u64) -> bool {
        if self.pending.as_ref().is_some_and(|p| p.seq == seq) {
            self.pending = None;
            return true;
        }
        false
    }

    /// Réponse « Abandonner » à la confirmation `seq` : le dépôt, les entrées et le plan
    /// retenus avant qu'elle ne soit proposée. Une réponse arrivée avant le plan n'attend
    /// jamais un plan à venir : refusée, et la préparation est oubliée.
    pub fn confirm(&mut self, seq: u64) -> Result<(RepoTarget, Vec<FileStatus>, P), String> {
        match self.pending.take() {
            Some(PendingDiscard { seq: s, target, entries, plan: Some(plan) }) if s == seq => Ok((target, entries, plan)),
            Some(p) if p.seq == seq => Err(tr(
                "The files were still being read when you confirmed. Nothing was changed: discard again.",
                "Les fichiers étaient encore en lecture lors de votre confirmation. Rien n'a été modifié : recommencez l'abandon.",
            )
            .into()),
            other => {
                self.pending = other;
                Err(tr("This confirmation is no longer valid. Nothing was changed.", "Cette confirmation n'est plus valable. Rien n'a été modifié.").into())
            }
        }
    }

    /// Confirmation `seq` fermée sans abandonner.
    pub fn cancel(&mut self, seq: u64) {
        self.abort(seq);
    }
}

/// La branche lue juste avant de pousser (`branch`, `oid`) est-elle celle affichée dans le
/// panneau au clic sur « Pousser » (`shown`) ? Une extraction ou un commit faits ailleurs
/// entre le clic et la lecture annulent le push.
pub fn check_push_branch(shown: Option<&BranchInfo>, branch: &str, oid: &str) -> Result<(), String> {
    let Some(shown) = shown else {
        return Err(tr(
            "The branch shown when you clicked Push is not known. Nothing was pushed.",
            "La branche affichée lors de votre clic sur Pousser n'est pas connue. Rien n'a été poussé.",
        )
        .into());
    };
    if shown.head.as_deref() != Some(branch) {
        let was = branch_label(shown);
        return Err(tr_format!(
            "The current branch is now “{branch}”, not “{was}” as shown when you clicked Push. Nothing was pushed.",
            "La branche courante est maintenant « {branch} », et non « {was} » comme affiché lors de votre clic sur Pousser. Rien n'a été poussé."
        ));
    }
    if shown.oid.as_deref() != Some(oid) {
        return Err(tr_format!(
            "“{branch}” moved to another commit since you clicked Push. Check it, then push again. Nothing was pushed.",
            "« {branch} » a changé de commit depuis votre clic sur Pousser. Vérifiez-la, puis poussez à nouveau. Rien n'a été poussé."
        ));
    }
    Ok(())
}

/// `check_push_branch` pour ce qu'une sonde pousserait (amont, ou chaque publication
/// proposée) ; un refus de la sonde ne pousse rien.
pub fn check_probe_branch(shown: Option<&BranchInfo>, probe: &PushProbe) -> Result<(), String> {
    match probe {
        PushProbe::Upstream(t) => check_push_branch(shown, &t.branch, &t.oid),
        PushProbe::Publish { choices, .. } => choices.iter().try_for_each(|t| check_push_branch(shown, &t.branch, &t.oid)),
        PushProbe::Blocked(_) => Ok(()),
    }
}

/// L'utilisateur est-il toujours sur le dépôt confirmé ? Sinon l'action est annulée.
pub fn check_selected(target: &RepoTarget, selected: Option<&FileKey>) -> Result<(), String> {
    if selected == Some(&target.key()) {
        return Ok(());
    }
    let name = target.name();
    Err(tr_format!(
        "You left the repository “{name}” since you confirmed. Nothing was changed.",
        "Vous avez quitté le dépôt « {name} » depuis votre confirmation. Rien n'a été modifié."
    ))
}

/// Publication d'une branche sans amont, en attente du choix explicite du distant :
/// une destination par distant, lue par inser-core (`git::push_probe`). `skipped` : les
/// distants non proposés parce qu'ils poussent vers plusieurs adresses ou ont des règles
/// de push (`remote.<nom>.push`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishPrompt {
    pub target: RepoTarget,
    pub choices: Vec<PushTarget>,
    pub skipped: Vec<String>,
}

impl PublishPrompt {
    pub fn branch(&self) -> &str {
        self.choices.first().map(|c| c.branch.as_str()).unwrap_or_default()
    }

    /// Destination confirmée par le bouton `remote`.
    pub fn choice(&self, remote: &str) -> Option<&PushTarget> {
        self.choices.iter().find(|c| c.remote == remote)
    }
}

/// Question posée avant la première publication.
pub fn publish_question(branch: &str) -> String {
    tr_format!(
        "The branch “{branch}” has no upstream. Choose where to publish it:",
        "La branche « {branch} » n'a pas de branche amont. Choisissez où la publier :"
    )
}

/// Libellé du bouton qui publie sur `remote`.
pub fn publish_label(remote: &str) -> String {
    tr_format!("Publish to “{remote}”", "Publier sur « {remote} »")
}

/// Distants non proposés à la publication (plusieurs adresses ou règles de push), ou rien.
pub fn publish_skipped(skipped: &[String]) -> Option<String> {
    if skipped.is_empty() {
        return None;
    }
    let names = skipped.iter().map(|r| tr_format!("“{r}”", "« {r} »")).collect::<Vec<_>>().join(", ");
    Some(tr_format!(
        "Not offered: {names} (several push addresses or custom push rules; push from a terminal).",
        "Non proposés : {names} (plusieurs adresses ou règles de push particulières ; poussez depuis un terminal)."
    ))
}

/// Teintes de tous les dépôts (fichiers, et dossiers qui en contiennent) et dossiers ignorés.
pub fn decorate<'a>(
    statuses: impl IntoIterator<Item = (&'a GitRepo, &'a inser_core::git::GitStatus)>,
) -> (HashMap<FileKey, Tone>, HashSet<FileKey>) {
    let mut tones: HashMap<FileKey, Tone> = HashMap::new();
    let mut ignored_dirs = HashSet::new();
    let raise = |tones: &mut HashMap<FileKey, Tone>, key: FileKey, tone: Tone| {
        let stronger = tones.get(&key).is_none_or(|c| tone.rank() > c.rank());
        if stronger {
            tones.insert(key, tone);
        }
    };
    for (repo, status) in statuses {
        let at = |path: &str| FileKey { machine: repo.machine.clone(), path: path.to_string() };
        for e in &status.entries {
            let tone = tone_of(e);
            if tone == Tone::Ignored {
                if e.entry.path.ends_with('/') {
                    ignored_dirs.insert(at(&e.abs_path));
                }
                tones.entry(at(&e.abs_path)).or_insert(Tone::Ignored);
                continue;
            }
            raise(&mut tones, at(&e.abs_path), tone);
            // Les dossiers prennent la teinte la plus forte de leur contenu.
            let folder_tone = if tone == Tone::Deleted { Tone::Modified } else { tone };
            let mut dir = parent_path(&e.abs_path);
            while dir.len() >= status.repo.len() {
                raise(&mut tones, at(dir), folder_tone);
                let next = parent_path(dir);
                if next == dir {
                    break;
                }
                dir = next;
            }
        }
    }
    (tones, ignored_dirs)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VPS: &str = "ssh:deploy@vps:22";

    fn repo(machine: &str, root: &str, folder_id: FolderId) -> GitRepo {
        GitRepo { root: root.into(), name: crate::paths::base_name(root).into(), machine: machine.into(), folder_id }
    }

    fn key(machine: &str, path: &str) -> FileKey {
        FileKey { machine: machine.into(), path: path.into() }
    }

    fn repos() -> Vec<GitRepo> {
        vec![repo("local", "/home/u/app", 1), repo("local", "/home/u/app/sub", 1), repo(VPS, "/home/u/app", 2)]
    }

    #[test]
    fn default_repo_garde_la_selection() {
        let r = repos();
        assert_eq!(default_repo(&r, Some(&r[2].key()), None), Some(r[2].key()));
    }

    #[test]
    fn default_repo_le_plus_profond_du_fichier_actif() {
        let r = repos();
        assert_eq!(default_repo(&r, None, Some(&key("local", "/home/u/app/sub/x.ts"))), Some(r[1].key()));
        assert_eq!(default_repo(&r, None, Some(&key(VPS, "/home/u/app/sub/x.ts"))), Some(r[2].key()));
        assert_eq!(default_repo(&r, Some(&key("local", "disparu")), Some(&key("local", "/ailleurs/x.ts"))), Some(r[0].key()));
        assert_eq!(default_repo(&[], None, None), None);
    }

    fn d(phase: DiscoveryPhase) -> FolderDiscovery {
        FolderDiscovery { phase, message: None, repos: vec![] }
    }

    #[test]
    fn view_phase_suit_la_selection_sinon_la_decouverte() {
        use DiscoveryPhase::*;
        let found = d(Repos);
        assert_eq!(view_phase(&[], None).0, GitPhase::Idle);
        assert_eq!(view_phase(&[&found], Some((false, None))).0, GitPhase::Loading);
        assert_eq!(view_phase(&[&found], Some((true, None))).0, GitPhase::Ready);
        assert_eq!(view_phase(&[&found], Some((true, Some("x")))), (GitPhase::Error, Some("x".into())));
        assert_eq!(view_phase(&[&d(NotRepo), &d(Loading)], None).0, GitPhase::Loading);
        assert_eq!(view_phase(&[&d(NotRepo)], None).0, GitPhase::NotRepo);
        assert_eq!(view_phase(&[&d(NotRepo), &d(Missing)], None).0, GitPhase::Missing);
    }

    fn entry(kind: EntryKind, path: &str, index: char, worktree: char) -> FileStatus {
        FileStatus {
            entry: StatusEntry { kind, path: path.into(), orig_path: None, index, worktree },
            abs_path: format!("/r/{}", path.trim_end_matches('/')),
        }
    }

    #[test]
    fn sections_teintes_et_lettres() {
        let entries = [
            entry(EntryKind::Changed, "a.rs", 'M', 'M'),
            entry(EntryKind::Changed, "b.rs", 'A', '.'),
            entry(EntryKind::Untracked, "c.rs", '?', '?'),
            entry(EntryKind::Unmerged, "d.rs", 'U', 'U'),
            entry(EntryKind::Ignored, "target/", '!', '!'),
        ];
        let g = groups_of(&entries);
        assert_eq!(g.staged.len(), 2);
        assert_eq!(g.unstaged.len(), 1);
        assert_eq!(g.untracked.len(), 1);
        assert_eq!(g.conflicted.len(), 1);
        assert_eq!(g.changed_count(), 4);
        assert_eq!(tone_of(&entries[1]), Tone::Added);
        assert_eq!(letter_of(&entries[0], Section::Unstaged), 'M');
        assert_eq!(row_tone(&entries[3], Section::Conflicted), Tone::Conflict);
        assert_eq!(letter_tone('R'), Tone::Added);
    }

    #[test]
    fn teintes_remontent_aux_dossiers() {
        let r = repo("local", "/r", 1);
        let status = inser_core::git::GitStatus {
            repo: "/r".into(),
            branch: BranchInfo::default(),
            entries: vec![
                entry(EntryKind::Changed, "src/a.rs", '.', 'D'),
                entry(EntryKind::Untracked, "src/b.rs", '?', '?'),
                entry(EntryKind::Ignored, "target/", '!', '!'),
            ],
        };
        let (tones, ignored) = decorate([(&r, &status)]);
        assert_eq!(tones.get(&key("local", "/r/src/a.rs")), Some(&Tone::Deleted));
        assert_eq!(tones.get(&key("local", "/r/src")), Some(&Tone::Modified));
        assert_eq!(tones.get(&key("local", "/r")), Some(&Tone::Modified));
        assert!(ignored.contains(&key("local", "/r/target")));
    }

    #[test]
    fn confirmation_distingue_les_depots_et_les_machines() {
        let local = discard_location("Delete?", "/work/demo", None);
        assert_eq!(local, "demo · Local\nDelete?\n\n/work/demo");
        let remote = discard_location("Delete?", "/autre/demo", Some("serveur\n1"));
        assert_eq!(remote, "demo · SSH · serveur\\n1\nDelete?\n\n/autre/demo");
    }

    #[test]
    fn branche_et_messages() {
        let b = BranchInfo { head: None, oid: Some("0123456789".into()), upstream: None, ahead: 0, behind: 0 };
        assert_eq!(branch_label(&b), "Detached HEAD (0123456)");
        let (msg, ok) = discard_prompt(&[entry(EntryKind::Untracked, "x/À faire.rs", '?', '?')]);
        assert_eq!(msg, "Delete “x/À faire.rs”? This file is untracked and will be permanently deleted.");
        assert_eq!(confirmation_path("src/une\nligne.rs"), "src/une\\nligne.rs");
        assert_eq!(confirmation_path(r"C:\dossier\l'exemple.txt"), r"C:\dossier\l'exemple.txt");
        assert_eq!(ok, "Delete");
        let (msg, ok) = discard_prompt(&[entry(EntryKind::Changed, "a", '.', 'M'), entry(EntryKind::Changed, "b", '.', 'M')]);
        assert_eq!(msg, "Discard changes to 2 files? All changes will be lost.");
        assert_eq!(ok, "Discard");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            let mut b = BranchInfo { head: None, oid: Some("0123456789".into()), upstream: Some("o/m".into()), ahead: 2, behind: 1 };
            assert_eq!(branch_label(&b), "HEAD détachée (0123456)");
            assert_eq!(sync_label(&b), "↑2 ↓1");
            b.head = Some("main".into());
            b.behind = 0;
            assert_eq!(branch_label(&b), "main");
            assert_eq!(sync_label(&b), "↑2");
            let (msg, ok) = discard_prompt(&[entry(EntryKind::Untracked, "x/c.rs", '?', '?')]);
            assert_eq!(msg, "Supprimer « x/c.rs » ? Ce fichier n'est pas suivi par Git : il sera définitivement supprimé.");
            assert_eq!(ok, "Supprimer");
            let (msg, ok) = discard_prompt(&[entry(EntryKind::Changed, "a", '.', 'M'), entry(EntryKind::Changed, "b", '.', 'M')]);
            assert_eq!(msg, "Abandonner les modifications de 2 fichiers ? Elles seront définitivement perdues.");
            assert_eq!(ok, "Abandonner");
        });
    }

    // --- Abandon lié au dépôt confirmé ---------------------------------------------

    /// Machines ouvertes `local` et `VPS` : leurs backends ne sont jamais appelés ici.
    fn machines() -> inser_core::commands::AppState {
        use inser_core::backend::local::LocalBackend;
        let state = inser_core::commands::AppState::with_remote(
            std::sync::Arc::new(LocalBackend),
            inser_core::remote::RemoteState::with_paths(None),
        );
        assert!(state.attach_machine(VPS, std::sync::Arc::new(LocalBackend)).is_none());
        state
    }

    thread_local! {
        static MACHINES: inser_core::commands::AppState = machines();
    }

    /// Dépôt confirmé, avec le bail actuel de sa machine.
    fn target(machine: &str, root: &str, folder_id: FolderId, generation: u64) -> RepoTarget {
        let lease = MACHINES.with(|m| m.machine_lease(machine).ok());
        RepoTarget { machine: machine.into(), root: root.into(), folder_id, generation, lease }
    }

    #[test]
    fn abandon_annule_apres_reconnexion_meme_cle_meme_chemin() {
        let state = machines();
        let e = entry(EntryKind::Changed, "a.rs", '.', 'M');
        let status = status_of("/r", vec![e.clone()]);
        let before = RepoTarget { lease: state.machine_lease(VPS).ok(), ..target(VPS, "/r", 1, 3) };
        // Reconnexion A -> A assez rapide pour que la liste n'ait pas bougé (même
        // génération) : l'état relu vient d'une autre connexion, le bail l'atteste.
        drop(state.replace_machine(VPS, std::sync::Arc::new(inser_core::backend::local::LocalBackend)));
        let after = RepoTarget { lease: state.machine_lease(VPS).ok(), ..before.clone() };
        let err = check_discard(&before, Some(&after), Some(&status), std::slice::from_ref(&e)).unwrap_err();
        assert_eq!(err, "The repository “r” was reopened since you confirmed. Nothing was changed.");
        // État pas encore relu depuis : même bail, la vue laisse passer, inser-core refuse
        // (commands::tests::git_lease_refuses_a_reconnected_machine_with_the_same_key).
        assert!(check_discard(&before, Some(&before), Some(&status), std::slice::from_ref(&e)).is_ok());
        // Sans bail (état jamais lu) : rien.
        let unread = RepoTarget { lease: None, ..before.clone() };
        assert!(check_discard(&unread, Some(&unread), Some(&status), std::slice::from_ref(&e)).is_err());
    }

    #[test]
    fn action_annulee_si_l_utilisateur_a_quitte_le_depot() {
        let a = target(VPS, "/r", 1, 3);
        assert!(check_selected(&a, Some(&key(VPS, "/r"))).is_ok());
        let err = check_selected(&a, Some(&key("local", "/r"))).unwrap_err();
        assert_eq!(err, "You left the repository “r” since you confirmed. Nothing was changed.");
        assert!(check_selected(&a, None).is_err());
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            let err = check_selected(&a, Some(&key(VPS, "/autre"))).unwrap_err();
            assert_eq!(err, "Vous avez quitté le dépôt « r » depuis votre confirmation. Rien n'a été modifié.");
        });
    }

    fn status_of(root: &str, entries: Vec<FileStatus>) -> inser_core::git::GitStatus {
        inser_core::git::GitStatus { repo: root.into(), branch: BranchInfo::default(), entries }
    }

    #[test]
    fn abandon_annule_apres_bascule_de_depot() {
        let a = target(VPS, "/r", 1, 3);
        let e = entry(EntryKind::Changed, "a.rs", '.', 'M');
        let status = status_of("/r", vec![e.clone()]);
        assert!(check_discard(&a, Some(&a), Some(&status), std::slice::from_ref(&e)).is_ok());
        // Machine A déconnectée : son dépôt n'est plus listé (la sélection est passée à B).
        let err = check_discard(&a, None, Some(&status), std::slice::from_ref(&e)).unwrap_err();
        assert_eq!(err, "The repository “r” is no longer available (disconnected or closed). Nothing was changed.");
        // A reconnectée : même machine, même racine homonyme, mais nouvelle génération.
        let again = target(VPS, "/r", 1, 4);
        let err = check_discard(&a, Some(&again), Some(&status), std::slice::from_ref(&e)).unwrap_err();
        assert_eq!(err, "The repository “r” was reopened since you confirmed. Nothing was changed.");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            let err = check_discard(&a, None, Some(&status), std::slice::from_ref(&e)).unwrap_err();
            assert_eq!(err, "Le dépôt « r » n'est plus disponible (déconnecté ou fermé). Rien n'a été modifié.");
            let err = check_discard(&a, Some(&again), Some(&status), std::slice::from_ref(&e)).unwrap_err();
            assert_eq!(err, "Le dépôt « r » a été rouvert depuis votre confirmation. Rien n'a été modifié.");
        });
    }

    #[test]
    fn generations_changent_a_la_reapparition() {
        let (mut g, mut next) = (HashMap::new(), 0);
        let r = repos();
        assign_generations(&mut g, &mut next, &r);
        let vps = (r[2].key(), r[2].folder_id);
        let first = g[&vps];
        // Relecture sans changement : même génération.
        assign_generations(&mut g, &mut next, &r);
        assert_eq!(g[&vps], first);
        // Machine déconnectée : le dépôt disparaît, puis revient à l'identique.
        assign_generations(&mut g, &mut next, &r[..2]);
        assert!(!g.contains_key(&vps));
        assign_generations(&mut g, &mut next, &r);
        assert_ne!(g[&vps], first);
        // Les autres dépôts n'ont pas bougé.
        assert_eq!(g.len(), 3);
    }

    #[test]
    fn abandon_depots_homonymes() {
        // Même racine sur deux machines, ou dans deux racines montées : dépôts distincts.
        let local_r = target("local", "/home/u/app", 1, 1);
        let vps_r = target(VPS, "/home/u/app", 2, 2);
        let other_mount = target("local", "/home/u/app", 5, 1);
        assert!(check_target(&local_r, Some(&vps_r)).is_err());
        assert!(check_target(&local_r, Some(&other_mount)).is_err());
        assert!(check_target(&local_r, Some(&local_r.clone())).is_ok());
        assert_eq!(local_r.key(), key("local", "/home/u/app"));
    }

    #[test]
    fn abandon_annule_si_le_fichier_a_change() {
        let t = target("local", "/r", 1, 1);
        let modified = entry(EntryKind::Changed, "a.rs", '.', 'M');
        let untracked = entry(EntryKind::Untracked, "n.rs", '?', '?');
        // Le fichier non suivi a été indexé entre-temps : on ne supprime pas.
        let staged = entry(EntryKind::Changed, "n.rs", 'A', '.');
        let status = status_of("/r", vec![modified.clone(), staged]);
        let err = check_discard(&t, Some(&t), Some(&status), &[modified.clone(), untracked]).unwrap_err();
        assert_eq!(err, "“n.rs” changed since you confirmed. Nothing was changed.");
        // Homonyme dans un autre dossier : pas le même fichier, chemin entier dans le message.
        let homonym = entry(EntryKind::Changed, "d2/a.rs", '.', 'M');
        let wanted = entry(EntryKind::Changed, "d1/a.rs", '.', 'M');
        let err = check_discard(&t, Some(&t), Some(&status_of("/r", vec![homonym])), &[wanted]).unwrap_err();
        assert_eq!(err, "“d1/a.rs” changed since you confirmed. Nothing was changed.");
        // Modification déjà indexée (plus rien dans l'arbre de travail).
        let now_staged = entry(EntryKind::Changed, "a.rs", 'M', '.');
        assert!(check_discard(&t, Some(&t), Some(&status_of("/r", vec![now_staged])), std::slice::from_ref(&modified)).is_err());
        // État inconnu : rien.
        assert!(check_discard(&t, Some(&t), None, std::slice::from_ref(&modified)).is_err());
        // Chemin hors de la racine confirmée : rien.
        let mut outside = modified.clone();
        outside.abs_path = "/ailleurs/a.rs".into();
        assert!(check_discard(&t, Some(&t), Some(&status_of("/r", vec![outside.clone()])), &[outside]).is_err());
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            let err = check_discard(&t, Some(&t), None, std::slice::from_ref(&modified)).unwrap_err();
            assert_eq!(err, "L'état de « r » n'est pas encore connu. Rien n'a été modifié.");
        });
    }

    // --- Première publication -------------------------------------------------------

    // La sonde, la publication et leurs refus sont testés dans inser-core (`git::tests`,
    // faux git) : la vue n'exécute plus git elle-même.
    #[test]
    fn libelles_de_publication() {
        let empty = PublishPrompt { target: target("local", "/r", 1, 1), choices: vec![], skipped: vec![] };
        assert_eq!(empty.branch(), "");
        assert!(empty.choice("origin").is_none());
        assert_eq!(publish_skipped(&[]), None);
        let skipped = ["mirror".to_string(), "backup".to_string()];
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(publish_question("main"), "La branche « main » n'a pas de branche amont. Choisissez où la publier :");
            assert_eq!(publish_label("origin"), "Publier sur « origin »");
            assert_eq!(
                publish_skipped(&skipped).as_deref(),
                Some("Non proposés : « mirror », « backup » (plusieurs adresses ou règles de push particulières ; poussez depuis un terminal).")
            );
        });
        assert_eq!(publish_label("origin"), "Publish to “origin”");
        assert_eq!(
            publish_skipped(&skipped).as_deref(),
            Some("Not offered: “mirror”, “backup” (several push addresses or custom push rules; push from a terminal).")
        );
    }

    // --- Moment de la décision -------------------------------------------------------

    /// La confirmation n'est proposée qu'avec un plan déjà retenu ; une réponse arrivée
    /// avant n'attend jamais le plan (qui serait lu après elle).
    #[test]
    fn abandon_confirmation_seulement_apres_la_lecture() {
        let t = target("local", "/r", 1, 1);
        let e = entry(EntryKind::Changed, "a.rs", '.', 'M');
        let mut q: DiscardQueue<&str> = DiscardQueue::default();
        let seq = q.begin(t.clone(), vec![e.clone()]).unwrap();
        assert!(q.preparing());
        // Deuxième clic pendant la lecture : ignoré, pas de deuxième confirmation.
        assert_eq!(q.begin(t.clone(), vec![e.clone()]), None);
        // Réponse avant le plan : refusée, et le plan arrivé ensuite n'ouvre ni n'exécute rien.
        let err = q.confirm(seq).unwrap_err();
        assert_eq!(err, "The files were still being read when you confirmed. Nothing was changed: discard again.");
        assert!(!q.ready(seq, "plan lu après la réponse"));
        assert!(q.confirm(seq).is_err());
        assert!(!q.preparing());

        // Ordre normal : lecture, puis confirmation proposée, puis réponse sur ce plan-là.
        let seq = q.begin(t.clone(), vec![e.clone()]).unwrap();
        assert!(q.ready(seq, "plan lu avant la confirmation"));
        assert!(!q.preparing());
        // Un plan tardif d'une autre préparation ne remplace pas celui confirmé.
        assert!(!q.ready(seq, "autre"));
        assert!(!q.ready(seq + 7, "autre"));
        let (target_back, entries, plan) = q.confirm(seq).unwrap();
        assert_eq!((target_back, plan), (t.clone(), "plan lu avant la confirmation"));
        assert_eq!(entries.iter().map(|x| &x.entry).collect::<Vec<_>>(), vec![&e.entry]);
        // Une seule exécution par confirmation.
        assert_eq!(q.confirm(seq).unwrap_err(), "This confirmation is no longer valid. Nothing was changed.");

        // Confirmation restée ouverte (fermée sans réponse) : un nouveau clic la remplace.
        let old = q.begin(t.clone(), vec![e.clone()]).unwrap();
        assert!(q.ready(old, "ancien"));
        let new = q.begin(t.clone(), vec![e.clone()]).unwrap();
        assert!(q.confirm(old).is_err());
        assert!(q.ready(new, "nouveau"));
        assert_eq!(q.confirm(new).unwrap().2, "nouveau");

        // Échec de la lecture ou annulation : oubliée.
        let seq = q.begin(t.clone(), vec![e.clone()]).unwrap();
        assert!(q.abort(seq));
        assert!(!q.abort(seq) && !q.ready(seq, "x"));
        let seq = q.begin(t, vec![e]).unwrap();
        assert!(q.ready(seq, "x"));
        q.cancel(seq);
        assert!(q.confirm(seq).is_err());
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            let mut q: DiscardQueue<()> = DiscardQueue::default();
            let seq = q.begin(target("local", "/r", 1, 1), vec![]).unwrap();
            assert_eq!(
                q.confirm(seq).unwrap_err(),
                "Les fichiers étaient encore en lecture lors de votre confirmation. Rien n'a été modifié : recommencez l'abandon."
            );
        });
    }

    /// Le push est lié à la branche et au commit affichés au clic. (Une `PushTarget` ne se
    /// fabrique que dans inser-core : `check_probe_branch` la lit par `check_push_branch`.)
    #[test]
    fn push_lie_a_la_branche_et_au_commit_affiches() {
        let shown = BranchInfo { head: Some("main".into()), oid: Some("c1c1".into()), upstream: Some("origin/main".into()), ahead: 1, behind: 0 };
        assert!(check_push_branch(Some(&shown), "main", "c1c1").is_ok());
        // Extraction d'une autre branche entre le clic et la lecture.
        assert_eq!(
            check_push_branch(Some(&shown), "feature", "c1c1").unwrap_err(),
            "The current branch is now “feature”, not “main” as shown when you clicked Push. Nothing was pushed."
        );
        // Commit ajouté entre le clic et la lecture.
        assert_eq!(
            check_push_branch(Some(&shown), "main", "d2d2").unwrap_err(),
            "“main” moved to another commit since you clicked Push. Check it, then push again. Nothing was pushed."
        );
        // HEAD détachée affichée, branche lue ensuite : refusé.
        let detached = BranchInfo { head: None, oid: Some("c1c1c1c1c1".into()), ..BranchInfo::default() };
        assert!(check_push_branch(Some(&detached), "main", "c1c1c1c1c1").unwrap_err().contains("not “Detached HEAD (c1c1c1c)”"));
        // Rien d'affiché : rien.
        assert!(check_push_branch(None, "main", "c1c1").is_err());
        // Une sonde qui ne pousserait rien n'est pas refusée ici (son motif est montré).
        assert!(check_probe_branch(Some(&shown), &PushProbe::Blocked("x".into())).is_ok());
        assert!(check_probe_branch(Some(&shown), &PushProbe::Publish { choices: vec![], skipped: vec![] }).is_ok());
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(
                check_push_branch(Some(&shown), "feature", "c1c1").unwrap_err(),
                "La branche courante est maintenant « feature », et non « main » comme affiché lors de votre clic sur Pousser. Rien n'a été poussé."
            );
            assert_eq!(
                check_push_branch(Some(&shown), "main", "d2d2").unwrap_err(),
                "« main » a changé de commit depuis votre clic sur Pousser. Vérifiez-la, puis poussez à nouveau. Rien n'a été poussé."
            );
        });
    }

    #[test]
    fn abandon_compare_l_entree_exacte() {
        let t = target("local", "/r", 1, 1);
        let changed = "“a.rs” changed since you confirmed. Nothing was changed.";
        let check = |confirmed: &FileStatus, now: Vec<FileStatus>| check_discard(&t, Some(&t), Some(&status_of("/r", now)), std::slice::from_ref(confirmed));
        // Supprimé à la confirmation, recréé depuis : `D` → `M`, même type d'entrée.
        let deleted = entry(EntryKind::Changed, "a.rs", '.', 'D');
        assert_eq!(check(&deleted, vec![entry(EntryKind::Changed, "a.rs", '.', 'M')]).unwrap_err(), changed);
        assert!(check(&deleted, vec![deleted.clone()]).is_ok());
        // Index modifié depuis (`.M` → `MM`).
        let modified = entry(EntryKind::Changed, "a.rs", '.', 'M');
        assert_eq!(check(&modified, vec![entry(EntryKind::Changed, "a.rs", 'M', 'M')]).unwrap_err(), changed);
        // Renommage dont l'origine a changé.
        let mut renamed = entry(EntryKind::Renamed, "a.rs", 'R', 'M');
        renamed.entry.orig_path = Some("old.rs".into());
        let mut other = renamed.clone();
        other.entry.orig_path = Some("autre.rs".into());
        assert_eq!(check(&renamed, vec![other]).unwrap_err(), changed);
        assert!(check(&renamed, vec![renamed.clone()]).is_ok());
        // Dossier apparu à la place du fichier supprimé (non suivi ou ignoré dessous).
        assert!(check(&deleted, vec![deleted.clone(), entry(EntryKind::Untracked, "a.rs/x", '?', '?')]).is_err());
        assert!(check(&deleted, vec![deleted.clone(), entry(EntryKind::Ignored, "a.rs/", '!', '!')]).is_err());
        // Homonyme voisin qui n'est pas dessous : sans effet.
        assert!(check(&deleted, vec![deleted.clone(), entry(EntryKind::Untracked, "a.rs.bak", '?', '?')]).is_ok());
    }

    #[test]
    fn abandon_refuse_dossiers_conflits_et_ignores() {
        let t = target("local", "/r", 1, 1);
        let nested = entry(EntryKind::Untracked, "imbrique/", '?', '?');
        let conflict = entry(EntryKind::Unmerged, "c.rs", 'U', 'U');
        let ignored = entry(EntryKind::Ignored, "x.log", '!', '!');
        let staged = entry(EntryKind::Changed, "s.rs", 'M', '.');
        for e in [&nested, &conflict, &ignored, &staged] {
            assert!(!can_discard(e), "{e:?}");
            let status = status_of("/r", vec![e.clone()]);
            assert!(check_discard(&t, Some(&t), Some(&status), std::slice::from_ref(e)).is_err(), "{e:?}");
        }
        assert!(can_discard(&entry(EntryKind::Untracked, "n.rs", '?', '?')));
        assert!(can_discard(&entry(EntryKind::Changed, "a.rs", '.', 'D')));
    }

    #[test]
    fn diff_action_suit_la_section() {
        use inser_ui::actions::GitSection;
        let e = |index, worktree, orig: Option<&str>| StatusEntry {
            kind: EntryKind::Changed,
            path: "b.rs".into(),
            orig_path: orig.map(Into::into),
            index,
            worktree,
        };
        let f = key("local", "/r/b.rs");
        let a = diff_action(f.clone(), "/r", &e('R', '.', Some("a.rs")), Section::Staged);
        assert!(a.staged && !a.added && !a.deleted);
        assert_eq!(a.orig_path.as_deref(), Some("a.rs"));
        assert_eq!(a.section, Some(GitSection::Staged));
        assert_eq!(a.repo.as_deref(), Some("/r"));
        assert!(diff_action(f.clone(), "/r", &e('A', '.', None), Section::Staged).added);
        assert!(diff_action(f.clone(), "/r", &e('D', '.', None), Section::Staged).deleted);
        let w = diff_action(f.clone(), "/r", &e('.', 'D', Some("x")), Section::Unstaged);
        assert!(!w.staged && w.deleted && w.orig_path.is_none());
        assert_eq!(diff_action(f, "/r", &e('?', '?', None), Section::Untracked).section, Some(GitSection::Untracked));
    }
}
