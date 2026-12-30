//! La relecture automatique, projet par projet et éteinte au départ : un nouveau commit, stable
//! [`STEADY_MS`], fait relire la PR d'une session active. Bornée : [`PER_DAY`] par jour et par projet,
//! [`MOST`] PR suivies. Brouillons et forks sont sautés, comme chez Claude Code. Inser fermé, rien ne part.

use super::*;

pub const STEADY_MS: i64 = 10 * 60_000;
pub const PER_DAY: usize = 5;
pub const MOST: usize = 5;
/// Échecs de suite avant la pause.
pub const FAILURES: u32 = 3;
/// Part d'un quota au-delà de laquelle rien ne part seul.
pub const QUOTA: f64 = 80.0;
const DAY_MS: i64 = 24 * 3600 * 1000;

/// Le choix de l'utilisateur pour un projet, et ce que la règle y a fait.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Rule {
    /// Le dossier tel que l'utilisateur le connaît.
    pub folder: String,
    /// Moteur choisi pour relire.
    pub reviewer: Option<String>,
    /// Départs des dernières 24 heures.
    pub runs: Vec<i64>,
    pub failures: u32,
    /// Dernière tête vue de chaque PR, par clé. Couper la règle les oublie : ce qui arrive ensuite n'est
    /// pas nouveau quand elle revient.
    pub(super) heads: BTreeMap<String, Seen>,
}

impl Rule {
    pub fn paused(&self) -> bool {
        self.failures >= FAILURES
    }

    fn recent(&self, now: i64) -> usize {
        self.runs.iter().filter(|at| now.saturating_sub(**at) < DAY_MS).count()
    }

    pub(super) fn ran(&mut self, now: i64) {
        self.runs.retain(|at| now.saturating_sub(*at) < DAY_MS);
        self.runs.push(now);
    }
}

/// La dernière tête vue d'une PR, et depuis quand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Seen {
    pub head: String,
    pub at_ms: i64,
    /// Déjà là quand la règle a commencé, ou déjà traitée.
    pub done: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Rules {
    /// Par dossier de projet ([`crate::catalog::folder_key`]).
    pub projects: BTreeMap<String, Rule>,
    /// Les têtes des fichiers d'avant, communes à tous les projets : lues, jamais réécrites.
    #[serde(rename = "heads", skip_serializing)]
    shared: BTreeMap<String, Seen>,
}

impl Rules {
    /// Donne à chaque projet les têtes que les fichiers d'avant gardaient en commun.
    pub(super) fn by_project(mut self) -> Self {
        for (pr, seen) in std::mem::take(&mut self.shared) {
            for rule in self.projects.values_mut() {
                rule.heads.entry(pr.clone()).or_insert_with(|| seen.clone());
            }
        }
        self
    }
}

/// Ce qui retient la relecture d'une PR suivie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    Closed,
    Draft,
    Fork,
    /// Aucun commit nouveau depuis la dernière fois.
    Known,
    /// Nouveau commit : attendre d'éventuels suivants.
    Settling,
    DayLimit,
    Quota,
    Paused,
}

impl Hold {
    pub fn label(self) -> &'static str {
        match self {
            Self::Closed => tr("PR closed", "PR fermée"),
            Self::Draft => tr("draft, skipped", "brouillon, sautée"),
            Self::Fork => tr("from another repository, skipped", "d'un autre dépôt, sautée"),
            Self::Known => tr("waiting for a new commit", "attend un nouveau commit"),
            Self::Settling => tr("new commit, review in 10 minutes", "nouveau commit, relecture dans 10 minutes"),
            Self::DayLimit => tr("5 reviews today, resumes tomorrow", "5 relectures aujourd'hui, reprend demain"),
            Self::Quota => tr("waiting: over 80% of a quota is used", "en attente : plus de 80 % d'un quota est utilisé"),
            Self::Paused => tr("paused after 3 failures", "en pause après 3 échecs"),
        }
    }
}

/// Faut-il relire maintenant ? Rend aussi ce qu'il faut retenir de la tête.
pub fn decide(rule: &Rule, seen: Option<&Seen>, pr: &PrSnapshot, quota: Option<f64>, now: i64) -> (Seen, Option<Hold>) {
    let head = pr.head_sha.to_ascii_lowercase();
    let seen = match seen {
        // Première vue : ce commit était là avant la règle.
        None => Seen { head, at_ms: now, done: true },
        Some(seen) if seen.head == head => seen.clone(),
        Some(_) => Seen { head, at_ms: now, done: false },
    };
    let own = pr.head_owner.as_deref().is_some_and(|owner| owner.eq_ignore_ascii_case(&pr.pr.owner));
    let hold = if pr.state != "OPEN" {
        Some(Hold::Closed)
    } else if !own {
        Some(Hold::Fork)
    } else if pr.is_draft {
        Some(Hold::Draft)
    } else if rule.paused() {
        Some(Hold::Paused)
    } else if seen.done {
        Some(Hold::Known)
    } else if now.saturating_sub(seen.at_ms) < STEADY_MS {
        Some(Hold::Settling)
    } else if rule.recent(now) >= PER_DAY {
        Some(Hold::DayLimit)
    } else if quota.is_some_and(|used| used >= QUOTA) {
        Some(Hold::Quota)
    } else {
        None
    };
    (seen, hold)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "45d8fb122a5c213192fac91280202a962f7c64e1";
    const B: &str = "55d8fb122a5c213192fac91280202a962f7c64e1";

    fn pr(head: &str) -> PrSnapshot {
        serde_json::from_value(serde_json::json!({
            "pr": { "host": "github.com", "owner": "o", "repo": "p", "number": 7 }, "url": "https://github.com/o/p/pull/7", "title": "t",
            "state": "OPEN", "baseRef": "main", "headRef": "f", "headSha": head, "headOwner": "O", "account": "a", "observedAtMs": 1,
        }))
        .unwrap()
    }

    #[test]
    fn seul_un_commit_nouveau_et_stable_fait_relire() {
        let rule = Rule::default();
        let (seen, hold) = decide(&rule, None, &pr(A), None, 0);
        assert_eq!(hold, Some(Hold::Known), "ce qui était là avant la règle ne coûte rien");
        let (seen, hold) = decide(&rule, Some(&seen), &pr(B), None, 1_000);
        assert_eq!((hold, seen.at_ms), (Some(Hold::Settling), 1_000));
        // Un second push repart de zéro.
        let (again, hold) = decide(&rule, Some(&seen), &pr(A), None, 9 * 60_000);
        assert_eq!((hold, again.at_ms), (Some(Hold::Settling), 9 * 60_000));
        assert_eq!(decide(&rule, Some(&seen), &pr(B), None, 1_000 + STEADY_MS).1, None);
        let done = Seen { done: true, ..seen };
        assert_eq!(decide(&rule, Some(&done), &pr(B), None, STEADY_MS * 9).1, Some(Hold::Known), "une fois par commit");
    }

    #[test]
    fn brouillon_fork_limites_et_pause_disent_leur_motif() {
        let ready = Seen { head: B.into(), at_ms: 0, done: false };
        let now = 2 * DAY_MS;
        let hold = |rule: &Rule, change: fn(&mut PrSnapshot), quota| {
            let mut pr = pr(B);
            change(&mut pr);
            decide(rule, Some(&ready), &pr, quota, now).1
        };
        let rule = Rule::default();
        assert_eq!(hold(&rule, |p| p.is_draft = true, None), Some(Hold::Draft));
        assert_eq!(hold(&rule, |p| p.head_owner = Some("ailleurs".into()), None), Some(Hold::Fork));
        assert_eq!(hold(&rule, |p| p.head_owner = None, None), Some(Hold::Fork), "origine inconnue : comme un fork");
        assert_eq!(hold(&rule, |p| p.state = "MERGED".into(), None), Some(Hold::Closed));
        assert_eq!(hold(&rule, |_| {}, Some(80.0)), Some(Hold::Quota));
        assert_eq!(hold(&rule, |_| {}, Some(79.9)), None);
        assert_eq!(hold(&Rule { failures: FAILURES, ..Rule::default() }, |_| {}, None), Some(Hold::Paused));
        let mut busy = Rule { runs: vec![now - DAY_MS - 1; 9], ..Rule::default() };
        assert_eq!(hold(&busy, |_| {}, None), None, "les départs d'hier ne comptent plus");
        for _ in 0..PER_DAY {
            busy.ran(now);
        }
        assert_eq!((hold(&busy, |_| {}, None), busy.runs.len()), (Some(Hold::DayLimit), PER_DAY));
    }
}
