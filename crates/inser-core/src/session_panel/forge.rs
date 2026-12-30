//! La forge d'une PR et ce qui la distingue (US106) : ses noms, ses mots, ce qu'elle ne sait pas faire.
//! GitHub est github.com. Tout autre hôte est une instance GitLab, qui doit être déclarée à la main.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;

use serde::{Deserialize, Serialize};

pub mod glab;

use super::pr_link::{FORGE_HOST, PrRef};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ForgeKind {
    #[default]
    GitHub,
    GitLab,
}

impl ForgeKind {
    pub fn is_github(&self) -> bool {
        *self == Self::GitHub
    }

    pub fn of_host(host: &str) -> Self {
        if host == FORGE_HOST { Self::GitHub } else { Self::GitLab }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::GitLab => "GitLab",
        }
    }

    /// Devant un numéro : `#12`, `!12`.
    pub fn mark(self) -> char {
        match self {
            Self::GitHub => '#',
            Self::GitLab => '!',
        }
    }

    /// Une phrase écrite pour GitHub, avec les mots de cette forge. Celles de GitHub ne changent pas d'un
    /// caractère. Ne pas y passer un titre ou un message : ils seraient réécrits aussi.
    pub fn words(self, text: impl Into<String>) -> String {
        let text = text.into();
        if self == Self::GitHub {
            return text;
        }
        // Le programme avant la forge : « gh auth login » n'est pas « GitHub ».
        const WORDS: [(&str, &str); 8] = [
            ("GitHub CLI", "GitLab CLI"), ("GitHub", "GitLab"), ("pull request", "merge request"), ("Pull request", "Merge request"),
            ("Pull Request", "Merge Request"), ("PR", "MR"), ("PRs", "MRs"), ("gh", "glab"),
        ];
        let mut out = String::with_capacity(text.len() + 16);
        let mut rest = text.as_str();
        while let Some(c) = rest.chars().next() {
            let start = !out.chars().next_back().is_some_and(char::is_alphanumeric);
            let found = WORDS.iter().filter(|_| start).find(|(from, _)| rest.strip_prefix(from).is_some_and(|after| {
                let after = after.strip_prefix('s').filter(|_| from.ends_with("request")).unwrap_or(after);
                !after.chars().next().is_some_and(char::is_alphanumeric)
            }));
            match found {
                Some((from, to)) => {
                    out.push_str(to);
                    rest = &rest[from.len()..];
                }
                None => {
                    out.push(c);
                    rest = &rest[c.len_utf8()..];
                }
            }
        }
        out
    }

    /// Un compte affichable. GitLab admet le point (`lib/gitlab/path_regex.rb`).
    pub fn valid_login(self, login: &str) -> bool {
        match self {
            Self::GitHub => super::pr_link::valid_login(login),
            Self::GitLab => gitlab_name(login),
        }
    }
}

// ---------- la forge affichée ----------
//
// Les écrans d'une PR parlent la langue de sa forge, comme l'interface parle celle de l'utilisateur. Un écran
// annonce sa forge avant de se dessiner ([`speak`]) ; [`tr`] et `forge_format!` remplacent alors ceux d'`i18n`.

thread_local! {
    static SPOKEN: Cell<ForgeKind> = const { Cell::new(ForgeKind::GitHub) };
    /// Phrases déjà traduites, par adresse du texte d'origine : autant que de textes dans le programme.
    static KNOWN: RefCell<HashMap<usize, &'static str>> = RefCell::default();
}

tokio::task_local! {
    static ASKED: ForgeKind;
}

/// La forge dont parlent les écrans qui suivent, sur ce fil d'exécution.
pub fn speak(kind: ForgeKind) {
    SPOKEN.set(kind);
}

pub fn spoken() -> ForgeKind {
    ASKED.try_with(|kind| *kind).unwrap_or_else(|_| SPOKEN.get())
}

/// Un travail de fond garde la forge de l'écran qui l'a lancé : ses phrases s'écrivent sur un autre fil.
pub fn keep<F: Future>(work: F) -> impl Future<Output = F::Output> {
    about(spoken(), work)
}

/// Un travail de fond sur cette forge.
pub fn about<F: Future>(kind: ForgeKind, work: F) -> impl Future<Output = F::Output> {
    ASKED.scope(kind, work)
}

/// Comme [`crate::i18n::tr`], avec les mots de la forge affichée.
pub fn tr(english: &'static str, french: &'static str) -> &'static str {
    let text = crate::i18n::tr(english, french);
    if spoken() == ForgeKind::GitHub {
        return text;
    }
    KNOWN.with_borrow_mut(|known| *known.entry(text.as_ptr() as usize).or_insert_with(|| {
        let words = spoken().words(text);
        if words == text { text } else { Box::leak(words.into_boxed_str()) }
    }))
}

/// `formatted` vient de `template` : ses parties fixes prennent les mots de la forge, ses valeurs restent telles
/// quelles. Une branche `gh-pages` ou un titre qui cite GitHub n'est jamais réécrit.
pub fn respoken(template: &str, formatted: String) -> String {
    let kind = spoken();
    if kind == ForgeKind::GitHub {
        return formatted;
    }
    let mut out = String::with_capacity(formatted.len() + 8);
    let mut rest = formatted.as_str();
    let fixed = fixed_parts(template);
    for (i, part) in fixed.iter().enumerate() {
        let at = if i + 1 == fixed.len() && i > 0 { rest.rfind(part.as_str()) } else { rest.find(part.as_str()) };
        let Some(at) = at else { break };
        out.push_str(&rest[..at]);
        out.push_str(&kind.words(part.as_str()));
        rest = &rest[at + part.len()..];
    }
    out.push_str(rest);
    out
}

/// Les textes entre les `{…}` d'un modèle, `{{` et `}}` compris.
fn fixed_parts(template: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' | '}' if chars.next_if_eq(&c).is_some() => parts.last_mut().expect("jamais vide").push(c),
            '{' => {
                while chars.next().is_some_and(|c| c != '}') {}
                parts.push(String::new());
            }
            c => parts.last_mut().expect("jamais vide").push(c),
        }
    }
    parts
}

/// `tr_format!`, avec les mots de la forge affichée.
#[macro_export]
macro_rules! forge_format {
    ($english:literal, $french:literal $(, $($args:tt)*)?) => {
        $crate::session_panel::forge::respoken($crate::i18n::tr($english, $french), $crate::tr_format!($english, $french $(, $($args)*)?))
    };
}

/// Ce que dit `detailed_merge_status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeReadiness {
    Ready,
    /// GitLab calcule encore : relire, ce n'est pas un refus.
    Waiting,
    Blocked,
}

/// Chaque état de fusion de GitLab et son motif (`detailed_merge_status_enum.rb`, 19.7.0). Un état inconnu bloque.
pub fn merge_status(status: &str) -> (MergeReadiness, &'static str) {
    use MergeReadiness::{Blocked, Ready, Waiting};
    use crate::i18n::tr;
    match status {
        "mergeable" => (Ready, tr("GitLab can merge it", "GitLab peut la fusionner")),
        "unchecked" | "checking" => (Waiting, tr("GitLab is checking whether it can be merged", "GitLab vérifie si elle peut être fusionnée")),
        "preparing" => (Waiting, tr("GitLab is still preparing it", "GitLab la prépare encore")),
        "approvals_syncing" => (Waiting, tr("GitLab is updating the approvals", "GitLab met les approbations à jour")),
        "ci_still_running" => (Blocked, tr("Its pipeline is still running", "Son pipeline tourne encore")),
        "ci_must_pass" => (Blocked, tr("Its pipeline must succeed first", "Son pipeline doit réussir d’abord")),
        "commits_status" => (Blocked, tr("The source branch is missing or has no commit", "La branche source manque ou n’a aucun commit")),
        "discussions_not_resolved" => (Blocked, tr("Its threads must be resolved first", "Ses fils doivent être résolus d’abord")),
        "draft_status" => (Blocked, tr("It is still a draft", "C’est encore un brouillon")),
        "not_open" => (Blocked, tr("It is not open", "Elle n’est pas ouverte")),
        "not_approved" => (Blocked, tr("It lacks an approval", "Il lui manque une approbation")),
        "requested_changes" => (Blocked, tr("A reviewer requested changes", "Une personne demande des changements")),
        "merge_request_blocked" => (Blocked, tr("Another merge request must be merged first", "Une autre merge request doit être fusionnée d’abord")),
        "status_checks_must_pass" => (Blocked, tr("External checks must pass first", "Des contrôles externes doivent réussir d’abord")),
        "jira_association_missing" => (Blocked, tr("Its title or description must cite a Jira issue", "Son titre ou sa description doit citer un ticket Jira")),
        "conflict" => (Blocked, tr("It conflicts with the target branch", "Elle est en conflit avec la branche cible")),
        "need_rebase" => (Blocked, tr("It must be rebased on the target branch", "Elle doit être rebasée sur la branche cible")),
        "locked_paths" | "locked_lfs_files" => (Blocked, tr("It changes locked files", "Elle change des fichiers verrouillés")),
        "merge_time" => (Blocked, tr("This project only merges at set times", "Ce projet ne fusionne qu’à certaines heures")),
        "security_policy_violations" => (Blocked, tr("It breaks a security policy", "Elle enfreint une règle de sécurité")),
        "title_regex" => (Blocked, tr("Its title does not follow the project’s rule", "Son titre ne suit pas la règle du projet")),
        _ => (Blocked, tr("GitLab gives a reason Inser does not know", "GitLab donne un motif qu’Inser ne connaît pas")),
    }
}

impl PrRef {
    pub fn kind(&self) -> ForgeKind {
        ForgeKind::of_host(&self.host)
    }

    /// Une merge request d'une instance GitLab ; `path` est le chemin complet du projet, groupes compris.
    pub fn gitlab(host: &str, path: &str, number: u64) -> Option<Self> {
        let (owner, repo) = path.rsplit_once('/')?;
        let valid = valid_instance(host) && number > 0 && owner.split('/').count() <= MAX_GROUPS && path.split('/').all(gitlab_name);
        valid.then(|| Self { host: host.into(), owner: owner.into(), repo: repo.into(), number })
    }

    /// Relue ou reçue, la référence est-elle de celles que sa forge admet, écrite à l'identique ?
    pub fn is_valid(&self) -> bool {
        match self.kind() {
            ForgeKind::GitHub => Self::github(&self.owner, &self.repo, self.number).as_ref() == Some(self),
            ForgeKind::GitLab => Self::gitlab(&self.host, &self.path(), self.number).as_ref() == Some(self),
        }
    }

    /// `propriétaire/dépôt`, ou `groupe/sous-groupe/projet`.
    pub fn path(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }
}

/// Groupes emboîtés au plus : le groupe et ses vingt ancêtres.
const MAX_GROUPS: usize = 21;

/// Un nom de groupe, de projet ou de compte GitLab.
fn gitlab_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    !name.is_empty()
        && name.len() <= 255
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !name.starts_with('-')
        && !name.ends_with('.')
        && ![".git", ".atom"].iter().any(|suffix| lower.ends_with(suffix))
}

/// Un hôte d'instance tel qu'il s'écrit : ASCII minuscule, au moins un point, ni port, ni adresse IP.
/// github.com et ses sous-domaines n'en sont jamais.
pub fn valid_instance(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    let label = |l: &&str| {
        !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-')
            && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    host.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(label)
        && !labels.last().is_some_and(|last| last.bytes().all(|b| b.is_ascii_digit()))
        && host != FORGE_HOST
        && !host.ends_with(".github.com")
}

#[cfg(test)]
mod tests;
