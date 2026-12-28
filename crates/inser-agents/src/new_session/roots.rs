//! US19 · racines d'une session : une racine principale et des dossiers supplémentaires sur le
//! même hôte. Pur, sauf la sonde locale ([`local_probe`]).
//!
//! - **Négociation** : `harness_status` doit annoncer `extraDirectoriesProtocol` 1 en RPC 4
//!   ([`ExtraDirectories::Negotiated`]). Sinon aucun dossier supplémentaire ne part.
//! - **Identité** : chaque dossier est sondé (chemin canonique, objet du système de fichiers,
//!   dépôt englobant) et l'hôte le valide (`harness_folder_kind`). Alias et doublons sont
//!   éliminés ; imbrication, même dépôt, absence ou autre hôte refusent le départ.
//! - **Accès réel** : la racine principale suit le placement annoncé par l'hôte. Un dossier
//!   supplémentaire reste en accès direct : la sélection ne crée aucune isolation.
//! - **Garde** : le départ multi-dépôt exige la négociation, des racines vérifiées, l'accord sur
//!   l'accès direct de la liste exacte et la preuve que l'hôte qualifie ses résultats par racine
//!   ([`RootAttribution`]) : `rootAttributionProtocol` 1 annoncé par l'hôte, sinon refus.
//! - **Mono-dépôt** : sans dossier supplémentaire, rien ne change ([`StartGate::Mono`]).

use std::path::{Component, Path};

use inser_core::i18n::tr;
use inser_core::tr_format;

use super::FolderState;
use crate::derive::{repo_name, shown_project};
use crate::harness::{ExtraDirectories, FolderReason, HarnessStatus, Placement, StartCall, StartWithRoots, review_names_roots};

mod probe;
pub mod review;

pub use probe::local_probe;
pub use review::SessionRoots;

#[cfg(test)]
pub(crate) mod double;
#[cfg(test)]
mod tests;

/// La machine qui exécute la session. `Remote` : un daemon joint par un relais (ses chemins ne
/// sont pas ceux d'ici). Une racine ne change jamais d'hôte en silence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RootHost {
    Local,
    Remote,
}

/// Clé stable d'une racine : son hôte et son chemin canonique.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RootKey {
    pub host: RootHost,
    pub canonical: String,
}

impl RootKey {
    pub fn local(canonical: &str) -> Self {
        Self { host: RootHost::Local, canonical: canonical.into() }
    }
}

/// Ce que la sonde établit d'un dossier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootIdentity {
    pub host: RootHost,
    /// Chemin absolu, liens résolus.
    pub canonical: String,
    /// Objet du système de fichiers (appareil, nœud) quand la plateforme le donne : deux
    /// écritures différentes du même dossier (casse, lien) restent un seul dossier.
    pub file_id: Option<(u64, u64)>,
    /// Le dossier du dépôt Git englobant (celui qui contient `.git`), s'il existe.
    pub repository: Option<String>,
}

impl RootIdentity {
    pub fn key(&self) -> RootKey {
        RootKey { host: self.host, canonical: self.canonical.clone() }
    }

    /// Le même dossier, quelle que soit son écriture.
    pub fn same_object(&self, other: &RootIdentity) -> bool {
        if self.host != other.host {
            return false;
        }
        match (self.file_id, other.file_id) {
            (Some(a), Some(b)) => a == b,
            _ => comparable(&self.canonical) == comparable(&other.canonical),
        }
    }

    /// `inner` est un sous-dossier strict de `self`.
    pub fn contains(&self, inner: &RootIdentity) -> bool {
        self.host == inner.host && !self.same_object(inner) && Path::new(&comparable(&inner.canonical)).starts_with(comparable(&self.canonical))
    }
}

/// Sur macOS et Windows, les volumes usuels ignorent la casse : la comparaison aussi. Refuser une
/// imbrication douteuse est sûr ; en manquer une ne l'est pas.
fn comparable(path: &str) -> String {
    let path = path.replace('\\', "/");
    let path = path.trim_end_matches('/');
    let path = if path.is_empty() { "/" } else { path };
    if cfg!(any(target_os = "macos", target_os = "windows")) { path.to_lowercase() } else { path.to_string() }
}

/// Pourquoi la sonde n'identifie pas un dossier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProbeError {
    NotAbsolute,
    Missing,
    NotDirectory,
    Unreadable,
}

pub type Probe = Result<RootIdentity, ProbeError>;

/// Un dossier choisi, avec sa sonde et ce que l'hôte en dit (`None` : lecture en cours).
#[derive(Debug, Clone, PartialEq)]
pub struct RootCandidate {
    pub requested: String,
    pub probe: Probe,
    pub host_view: Option<FolderState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RootRole {
    Primary,
    Extra,
}

/// L'accès réel de l'agent à la racine.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RootAccess {
    /// Worktree propre à la session, créé par l'hôte à partir de `from`.
    Isolated { from: Option<String> },
    /// L'agent lit et écrit le dossier lui-même.
    Direct,
}

/// Où vont les changements de la racine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GitDestination {
    /// La branche de la session, publiable depuis la revue.
    TaskBranch,
    /// La copie de travail du dossier lui-même : elle ne part que par « Publier », après relecture.
    FolderCheckout,
    NoRepository,
}

/// L'état d'une racine dans le plan.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RootState {
    /// L'hôte n'a pas encore répondu.
    Checking,
    Retained,
    /// Même dossier que la ligne `of` : éliminé de la liste envoyée.
    Duplicate { of: usize },
    /// Contient ou est contenu par la ligne `with`.
    Nested { with: usize },
    /// Même dépôt Git que la ligne `with`.
    SameRepository { with: usize },
    OtherHost,
    Missing,
    NotAbsolute,
    NotDirectory,
    Unreadable,
    HostError(String),
}

impl RootState {
    /// Refuse le départ multi-dépôt tant que le dossier n'est pas retiré.
    pub fn blocks(&self) -> bool {
        !matches!(self, Self::Retained | Self::Duplicate { .. })
    }
}

/// Une ligne du plan, dans l'ordre de la sélection (la principale d'abord).
#[derive(Debug, Clone, PartialEq)]
pub struct RootLine {
    pub role: RootRole,
    pub requested: String,
    pub identity: Option<RootIdentity>,
    pub access: Option<RootAccess>,
    pub git: Option<GitDestination>,
    pub state: RootState,
}

impl RootLine {
    fn path(&self) -> &str {
        self.identity.as_ref().map_or(self.requested.as_str(), |i| i.canonical.as_str())
    }

    pub fn name(&self) -> String {
        repo_name(self.path())
    }

    pub fn role_text(&self) -> &'static str {
        match self.role {
            RootRole::Primary => tr("Primary", "Principal"),
            RootRole::Extra => tr("Additional", "Supplémentaire"),
        }
    }

    pub fn access_text(&self) -> String {
        match &self.access {
            Some(RootAccess::Isolated { from: Some(from) }) => {
                tr_format!("Isolated worktree from {from}", "Worktree isolé à partir de {from}")
            }
            Some(RootAccess::Isolated { from: None }) => tr("Isolated worktree from a detached HEAD", "Worktree isolé à partir d’une HEAD détachée").into(),
            Some(RootAccess::Direct) if self.role == RootRole::Extra => tr(
                "Direct access would change files here, without a worktree. No access granted.",
                "Accès direct sans worktree si autorisé. Aucun accès accordé.",
            )
            .into(),
            Some(RootAccess::Direct) => tr("Direct access · the folder itself", "Accès direct · le dossier lui-même").into(),
            None => tr("Access not confirmed", "Accès non confirmé").into(),
        }
    }

    pub fn git_text(&self) -> String {
        match self.git {
            Some(GitDestination::TaskBranch) => tr("Git · session branch, published from review", "Git · branche de la session, publiée depuis la revue"),
            Some(GitDestination::FolderCheckout) => tr("Git · this folder’s own checkout, sent only when you publish it", "Git · copie de travail du dossier, envoyée seulement si tu la publies"),
            Some(GitDestination::NoRepository) => tr("Git · no repository", "Git · aucun dépôt"),
            None => tr("Git · unknown", "Git · inconnu"),
        }
        .into()
    }

    pub fn state_text(&self, plan: &RootPlan) -> String {
        let other = |i: usize| plan.display_name(i);
        match &self.state {
            RootState::Checking => tr("Checking with the host…", "Vérification par l’hôte…").into(),
            RootState::Retained => tr("Checked by the host", "Vérifié par l’hôte").into(),
            RootState::Duplicate { of } => {
                let of = other(*of);
                tr_format!("Same folder as {of} · removed from the list", "Même dossier que {of} · retiré de la liste")
            }
            RootState::Nested { with } => {
                let with = other(*with);
                tr_format!("Overlaps {with} · remove one of them", "Chevauche {with} · retire l’un des deux")
            }
            RootState::SameRepository { with } => {
                let with = other(*with);
                tr_format!("Same Git repository as {with} · remove one of them", "Même dépôt Git que {with} · retire l’un des deux")
            }
            RootState::OtherHost => tr("Not on the session’s machine", "Pas sur la machine de la session").into(),
            RootState::Missing => tr("Folder not found", "Dossier introuvable").into(),
            RootState::NotAbsolute => tr("Not an absolute path", "Chemin non absolu").into(),
            RootState::NotDirectory => tr("Not a folder", "Pas un dossier").into(),
            RootState::Unreadable => tr("Folder can’t be read", "Dossier illisible").into(),
            RootState::HostError(e) => e.clone(),
        }
    }
}

/// Les racines choisies telles que l'hôte et la sonde les voient.
#[derive(Debug, Clone, PartialEq)]
pub struct RootPlan {
    pub session_host: RootHost,
    pub lines: Vec<RootLine>,
}

fn has_repository(view: Option<&FolderState>, identity: Option<&RootIdentity>) -> Option<bool> {
    match view {
        Some(FolderState::Ready(kind)) => Some(kind.kind == Placement::Worktree || matches!(kind.reason, Some(FolderReason::NoCommit | FolderReason::InPlace)) || identity.is_some_and(|i| i.repository.is_some())),
        _ => None,
    }
}

fn line(role: RootRole, session_host: RootHost, c: &RootCandidate) -> RootLine {
    let identity = c.probe.clone().ok();
    let mut state = match &c.probe {
        Err(ProbeError::NotAbsolute) => RootState::NotAbsolute,
        Err(ProbeError::Missing) => RootState::Missing,
        Err(ProbeError::NotDirectory) => RootState::NotDirectory,
        Err(ProbeError::Unreadable) => RootState::Unreadable,
        Ok(id) if id.host != session_host => RootState::OtherHost,
        Ok(_) => match &c.host_view {
            None | Some(FolderState::Loading) => RootState::Checking,
            Some(FolderState::Error(e)) => RootState::HostError(e.clone()),
            Some(FolderState::Ready(kind)) if kind.reason == Some(FolderReason::Missing) => RootState::Missing,
            Some(FolderState::Ready(_)) => RootState::Retained,
        },
    };
    // L'hôte dit le dossier absent : il prime, même quand la sonde le voit.
    if matches!(&c.host_view, Some(FolderState::Ready(kind)) if kind.reason == Some(FolderReason::Missing)) && state != RootState::OtherHost {
        state = RootState::Missing;
    }
    let repository = has_repository(c.host_view.as_ref(), identity.as_ref());
    let (access, git) = match (&c.host_view, role) {
        (Some(FolderState::Ready(kind)), RootRole::Primary) if kind.kind == Placement::Worktree => {
            (Some(RootAccess::Isolated { from: kind.branch.clone() }), Some(GitDestination::TaskBranch))
        }
        (Some(FolderState::Ready(_)), _) => {
            (Some(RootAccess::Direct), Some(if repository == Some(true) { GitDestination::FolderCheckout } else { GitDestination::NoRepository }))
        }
        _ => (None, None),
    };
    RootLine { role, requested: c.requested.clone(), identity, access, git, state }
}

/// Le plan des racines : la principale, puis les supplémentaires dans l'ordre choisi.
pub fn plan_roots(session_host: RootHost, primary: &RootCandidate, extras: &[RootCandidate]) -> RootPlan {
    let mut lines = vec![line(RootRole::Primary, session_host, primary)];
    lines.extend(extras.iter().map(|c| line(RootRole::Extra, session_host, c)));
    for i in 1..lines.len() {
        if lines[i].state.blocks() && lines[i].state != RootState::Checking {
            continue;
        }
        let Some(me) = lines[i].identity.clone() else { continue };
        let earlier = (0..i).filter(|&j| !matches!(lines[j].state, RootState::Duplicate { .. }));
        let mut found = None;
        for j in earlier {
            let Some(other) = lines[j].identity.as_ref() else { continue };
            if me.same_object(other) {
                found = Some(RootState::Duplicate { of: j });
                break;
            }
            if me.contains(other) || other.contains(&me) {
                found.get_or_insert(RootState::Nested { with: j });
            } else if me.repository.is_some() && me.repository == other.repository {
                found.get_or_insert(RootState::SameRepository { with: j });
            }
        }
        if let Some(state) = found {
            lines[i].state = state;
        }
    }
    RootPlan { session_host, lines }
}

/// L'hôte qualifie-t-il chaque autorisation, diff et publication par une racine vérifiée ?
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RootAttribution {
    Proven,
    Unproven,
}

impl RootAttribution {
    /// Seule une annonce réelle de l'hôte le prouve. Bash ne la fait pas.
    pub fn of(status: &HarnessStatus) -> Self {
        if review_names_roots(status) { Self::Proven } else { Self::Unproven }
    }
}

/// Pourquoi une session multi-dépôt ne part pas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateRefusal {
    NotNegotiated(ExtraDirectories),
    Root { index: usize, state: RootState },
    AttributionUnproven,
    DirectAccessUnconfirmed,
}

impl GateRefusal {
    pub fn text(&self, plan: &RootPlan) -> String {
        match self {
            Self::NotNegotiated(ExtraDirectories::OtherVersion(v)) => tr_format!(
                "The host offers additional folders in version {v}, which Inser doesn’t support. Remove the additional folders or start one session per repository.",
                "L’hôte propose les dossiers supplémentaires en version {v}, qu’Inser ne prend pas en charge. Retire les dossiers supplémentaires ou démarre une session par dépôt."
            ),
            Self::NotNegotiated(_) => tr(
                "This host doesn’t announce additional folders. Remove them or start one session per repository.",
                "Cet hôte n’annonce pas les dossiers supplémentaires. Retire-les ou démarre une session par dépôt.",
            )
            .into(),
            Self::Root { index, .. } => {
                let line = &plan.lines[*index];
                let (name, why) = (plan.display_name(*index), line.state_text(plan));
                tr_format!("{name} · {why}. Remove this folder or prepare another session.", "{name} · {why}. Retire ce dossier ou prépare une autre session.")
            }
            Self::AttributionUnproven => tr(
                "This host doesn’t identify each folder in its approvals, changes, and publications. To keep each repository’s decisions separate, remove the additional folders or start one session per repository.",
                "Cet hôte n’identifie pas chaque dossier dans ses approbations, changements et publications. Pour garder les décisions de chaque dépôt séparées, retire les dossiers supplémentaires ou démarre une session par dépôt.",
            )
            .into(),
            Self::DirectAccessUnconfirmed => tr(
                "Additional folders aren’t isolated: a file you approve is written there directly. Confirm direct access to start.",
                "Les dossiers supplémentaires ne sont pas isolés : un fichier accepté y est écrit directement. Confirme l’accès direct pour démarrer.",
            )
            .into(),
        }
    }
}

/// Les dossiers confirmés à l'écran, relus sur le disque juste avant le départ : l'hôte reçoit
/// des chemins, et un autre dossier peut avoir pris l'un d'eux depuis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Departure {
    primary: RootIdentity,
    extras: Vec<RootIdentity>,
}

impl Departure {
    /// Les chemins canoniques envoyés dans `extraDirectories`.
    pub fn extra_directories(&self) -> Vec<String> {
        self.extras.iter().map(|r| r.canonical.clone()).collect()
    }

    /// Lectures de disque : à appeler hors du fil de l'interface.
    pub fn check(&self) -> Result<(), String> {
        for root in std::iter::once(&self.primary).chain(&self.extras) {
            let same = local_probe(&root.canonical).is_ok_and(|now| now.same_object(root) && now.canonical == root.canonical);
            if !same {
                let name = shown_project(&repo_name(&root.canonical));
                return Err(tr_format!(
                    "{name} changed since it was shown. Review the folders, then send again.",
                    "{name} a changé depuis l’affichage. Vérifie les dossiers, puis envoie à nouveau."
                ));
            }
        }
        Ok(())
    }
}

/// Ce que permet l'envoi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartGate {
    /// Une seule racine : le départ actuel, inchangé.
    Mono,
    Multi { extra_directories: Vec<String> },
    Refused(Vec<GateRefusal>),
}

impl StartGate {
    /// Les paramètres de `harness_start` ; `None` si le départ est refusé.
    pub fn start(&self, start: StartCall) -> Option<StartWithRoots> {
        match self {
            Self::Mono => Some(StartWithRoots { start, extra_directories: vec![] }),
            Self::Multi { extra_directories } => Some(StartWithRoots { start, extra_directories: extra_directories.clone() }),
            Self::Refused(_) => None,
        }
    }
}

impl RootPlan {
    /// Les dossiers homonymes montrent le suffixe distinctif le plus court.
    /// Deux parents au plus, puis le rang pour les alias ou les suffixes identiques.
    pub fn display_name(&self, index: usize) -> String {
        let Some(line) = self.lines.get(index) else { return String::new() };
        let name = line.name();
        let peers: Vec<_> = self.lines.iter().enumerate()
            .filter(|(i, other)| *i != index && comparable(&other.name()) == comparable(&name))
            .map(|(_, other)| other)
            .collect();
        if peers.is_empty() {
            return shown_project(&name);
        }
        let suffix = |row: &RootLine, depth| {
            let mut names: Vec<_> = Path::new(row.path()).components().rev().take(depth)
                .filter_map(|c| if let Component::Normal(part) = c { part.to_str() } else { None })
                .collect();
            names.reverse();
            names.join("/")
        };
        for depth in 2..=3 {
            let short = suffix(line, depth);
            if short.contains('/') && peers.iter().all(|other| comparable(&suffix(other, depth)) != comparable(&short)) {
                return shown_project(&short);
            }
        }
        format!("{} ({})", shown_project(&name), index + 1)
    }

    /// Au moins un dossier supplémentaire choisi, doublon compris.
    pub fn has_extras(&self) -> bool {
        self.lines.len() > 1
    }

    fn retained(&self) -> impl Iterator<Item = &RootLine> {
        self.lines.iter().skip(1).filter(|l| l.state == RootState::Retained)
    }

    /// Les chemins envoyés dans `extraDirectories` : canoniques, sans doublon.
    pub fn extra_directories(&self) -> Vec<String> {
        self.retained().filter_map(|l| l.identity.as_ref().map(|i| i.canonical.clone())).collect()
    }

    /// Ce que l'envoi relit puis transmet ; `None` sans dossier supplémentaire retenu.
    pub fn departure(&self) -> Option<Departure> {
        let extras: Vec<_> = self.retained().filter_map(|l| l.identity.clone()).collect();
        let primary = self.lines.first()?.identity.clone()?;
        (!extras.is_empty()).then_some(Departure { primary, extras })
    }

    /// Les racines en accès direct, auxquelles l'accord s'applique (liste exacte).
    pub fn direct_keys(&self) -> Vec<RootKey> {
        self.retained().filter(|l| l.access == Some(RootAccess::Direct)).filter_map(|l| l.identity.as_ref().map(RootIdentity::key)).collect()
    }

    /// Mono si aucun dossier supplémentaire ne reste ; sinon toutes les garanties, ou un refus.
    pub fn gate(&self, negotiation: ExtraDirectories, attribution: RootAttribution, direct_ack: &[RootKey]) -> StartGate {
        let pending = self.lines.iter().skip(1).any(|l| l.state.blocks());
        if !pending && self.extra_directories().is_empty() {
            return StartGate::Mono;
        }
        let mut why = Vec::new();
        if negotiation != ExtraDirectories::Negotiated {
            why.push(GateRefusal::NotNegotiated(negotiation));
        }
        for (index, line) in self.lines.iter().enumerate() {
            if line.state.blocks() {
                why.push(GateRefusal::Root { index, state: line.state.clone() });
            }
        }
        if why.is_empty() && attribution != RootAttribution::Proven {
            why.push(GateRefusal::AttributionUnproven);
        }
        if why.is_empty() {
            let mut wanted = self.direct_keys();
            let mut given = direct_ack.to_vec();
            wanted.sort();
            given.sort();
            given.dedup();
            if wanted != given {
                why.push(GateRefusal::DirectAccessUnconfirmed);
            }
        }
        if why.is_empty() { StartGate::Multi { extra_directories: self.extra_directories() } } else { StartGate::Refused(why) }
    }

    /// Contrôle au départ : `None` si les racines sont encore celles montrées.
    pub fn holds(&self, now: &RootPlan) -> Option<String> {
        if self.session_host != now.session_host || self.lines.len() != now.lines.len() {
            return Some(tr("The folders changed. Review them, then send again.", "Les dossiers ont changé. Vérifie-les, puis envoie à nouveau.").into());
        }
        for (index, (shown, now_line)) in self.lines.iter().zip(&now.lines).enumerate() {
            let same = match (&shown.identity, &now_line.identity) {
                (Some(a), Some(b)) => a.same_object(b) && a.canonical == b.canonical,
                _ => false,
            };
            if !same || shown.state != now_line.state || shown.access != now_line.access {
                let name = self.display_name(index);
                return Some(tr_format!(
                    "{name} changed since it was shown. Review the folders, then send again.",
                    "{name} a changé depuis l’affichage. Vérifie les dossiers, puis envoie à nouveau."
                ));
            }
        }
        None
    }

    /// Les racines d'une session prête à partir ; `None` si la principale n'est pas identifiée.
    pub fn session_roots(&self, attribution: RootAttribution) -> Option<SessionRoots> {
        let primary = self.lines.first()?.identity.clone()?;
        let extras = self.retained().filter_map(|l| l.identity.clone()).collect();
        Some(SessionRoots::new(primary, extras, attribution))
    }
}

/// Le chemin tel que l'hôte le reçoit : sans le préfixe `\\?\` de Windows devant un lecteur.
pub(crate) fn wire_path(path: &Path) -> Result<String, ProbeError> {
    // Un alias au nom UTF-8 peut pointer vers une cible dont le nom ne
    // l’est pas. Un caractère de remplacement désignerait un autre projet.
    let text = path.to_str().ok_or(ProbeError::Unreadable)?;
    Ok(match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest,
        _ => text,
    }.to_owned())
}

/// Un chemin absolu sur cette plateforme, sans composant `..` à résoudre côté hôte.
pub(crate) fn plain_absolute(path: &Path) -> bool {
    path.is_absolute() && !path.components().any(|c| matches!(c, Component::ParentDir))
}
