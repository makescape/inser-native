//! Double strict de la pile, pour les tests et la démonstration (`automation` + harness simulé,
//! [`super::mock_requested`]). Un dépôt en mémoire : branches qualifiées (`propriétaire:branche`),
//! commits, PR, verdicts, compteurs d'effets et pannes injectables. Aucune commande, aucun réseau.
//! Il refuse toute requête qui ne correspond pas exactement à son état (compte, tête, base,
//! brouillon, doublon). Il n'offre ni push, ni réécriture, ni fusion : seul le squash d'US17 est
//! simulé explicitement ([`World::squash_merge`]) et une réécriture faite hors d'Inser est
//! comptée à part ([`World::rebase_outside`]).
#![cfg_attr(not(any(test, feature = "automation")), allow(dead_code))]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use super::super::pr_ci::full_sha;
use super::super::pr_ci::squash::{SquashPath, SquashReceipt};
use super::*;

/// Un commit et les fichiers qu'il touche.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub sha: String,
    pub files: Vec<String>,
}

/// Une PR du double.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DoublePr {
    pub number: u64,
    pub title: String,
    pub head_owner: String,
    pub head_ref: String,
    pub base_ref: String,
    pub base_sha: String,
    pub state: LayerState,
    pub draft: bool,
}

/// Les effets comptés. `force_pushes` et `rewrites` n'ont aucun chemin qui les incrémente.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Effects {
    pub reads: u32,
    pub compares: u32,
    pub retargets: u32,
    pub children: u32,
    /// Fusions simulées (US17), jamais déclenchées par la pile.
    pub squashes: u32,
    pub refused: u32,
    pub force_pushes: u32,
    pub rewrites: u32,
    /// Réécritures faites hors d'Inser (simulation de la personne).
    pub outside_rewrites: u32,
}

/// Un changement distant appliqué après une lecture donnée (pendant le clic ou le travail).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Un nouveau commit sur une branche du dépôt.
    PushCommit { branch: String, file: String },
    /// La forge répond pour un autre compte.
    Account(String),
    /// Une PR change de base sur la forge.
    Retarget { number: u64, base_ref: String },
}

/// Les pannes injectables.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Faults {
    /// L'effet est appliqué, la réponse est perdue.
    pub lose_reply: bool,
    pub unavailable: bool,
    /// Lectures et comparaisons incomplètes (pagination interrompue).
    pub incomplete: bool,
    /// Appliqué juste après la lecture numéro `.0`.
    pub after_read: Option<(u32, Change)>,
}

/// Le dépôt simulé.
#[derive(Clone, Debug)]
pub struct World {
    pub owner: String,
    pub repo: String,
    pub account: String,
    pub default_branch: String,
    /// `propriétaire:branche` → historique linéaire, de la racine à la tête.
    pub branches: BTreeMap<String, Vec<Commit>>,
    pub prs: Vec<DoublePr>,
    pub verdicts: BTreeMap<u64, Verdict>,
    /// Branches proposées comme couches enfants.
    pub candidates: Vec<String>,
    pub effects: Effects,
    pub faults: Faults,
    /// Journal des effets, dans l'ordre.
    pub log: Vec<String>,
    serial: u64,
}

impl World {
    pub fn new(owner: &str, repo: &str, account: &str) -> Self {
        let mut world = Self {
            owner: owner.into(),
            repo: repo.into(),
            account: account.into(),
            default_branch: "main".into(),
            branches: BTreeMap::new(),
            prs: Vec::new(),
            verdicts: BTreeMap::new(),
            candidates: Vec::new(),
            effects: Effects::default(),
            faults: Faults::default(),
            log: Vec::new(),
            serial: 0,
        };
        let root = world.commit(&["README.md"]);
        world.branches.insert(world.qualified("main"), vec![root]);
        world
    }

    fn commit(&mut self, files: &[&str]) -> Commit {
        self.serial += 1;
        Commit { sha: format!("{:040x}", 0xc0de_0000_u64 + self.serial), files: files.iter().map(|f| f.to_string()).collect() }
    }

    /// `branche` dans le dépôt de base, ou `propriétaire:branche` tel quel.
    pub fn qualified(&self, branch: &str) -> String {
        if branch.contains(':') { branch.into() } else { format!("{}:{branch}", self.owner) }
    }

    pub fn tip(&self, branch: &str) -> Option<String> {
        self.branches.get(&self.qualified(branch)).and_then(|h| h.last()).map(|c| c.sha.clone())
    }

    /// Crée `branch` depuis `from`, avec un commit par liste de fichiers.
    pub fn branch(&mut self, branch: &str, from: &str, commits: &[&[&str]]) {
        let mut history = self.branches.get(&self.qualified(from)).cloned().unwrap_or_default();
        for files in commits {
            history.push(self.commit(files));
        }
        let key = self.qualified(branch);
        self.branches.insert(key, history);
    }

    /// Un nouveau commit sur `branch` : sa tête avance.
    pub fn push_commit(&mut self, branch: &str, file: &str) {
        let commit = self.commit(&[file]);
        let key = self.qualified(branch);
        if let Some(history) = self.branches.get_mut(&key) {
            history.push(commit);
        }
    }

    pub fn open_pr(&mut self, number: u64, head: &str, base_ref: &str, draft: bool) {
        let qualified = self.qualified(head);
        let (head_owner, head_ref) = qualified.split_once(':').map(|(o, r)| (o.to_string(), r.to_string())).unwrap_or_default();
        let base_sha = self.tip(base_ref).unwrap_or_default();
        self.prs.push(DoublePr {
            number,
            title: format!("Layer {head_ref}"),
            head_owner,
            head_ref,
            base_ref: base_ref.into(),
            base_sha,
            state: LayerState::Open,
            draft,
        });
    }

    pub fn pr(&self, number: u64) -> Option<&DoublePr> {
        self.prs.iter().find(|p| p.number == number)
    }

    fn pr_mut(&mut self, number: u64) -> Option<&mut DoublePr> {
        self.prs.iter_mut().find(|p| p.number == number)
    }

    pub fn pr_ref(&self, number: u64) -> PrRef {
        PrRef::github(&self.owner, &self.repo, number).unwrap_or_else(|| PrRef::github("invalid", "invalid", 1).expect("ref"))
    }

    fn head_sha(&self, pr: &DoublePr) -> String {
        self.tip(&format!("{}:{}", pr.head_owner, pr.head_ref)).unwrap_or_default()
    }

    pub fn set_verdict(&mut self, number: u64, verdict: Verdict) {
        self.verdicts.insert(number, verdict);
    }

    /// Renomme une branche du dépôt ; `update_bases` : la forge suit le renommage dans les bases.
    pub fn rename_branch(&mut self, old: &str, new: &str, update_bases: bool) {
        let Some(history) = self.branches.remove(&self.qualified(old)) else { return };
        let key = self.qualified(new);
        self.branches.insert(key, history);
        let owner = self.owner.clone();
        for pr in &mut self.prs {
            if pr.head_owner == owner && pr.head_ref == old {
                pr.head_ref = new.into();
            }
            if update_bases && pr.base_ref == old {
                pr.base_ref = new.into();
            }
        }
    }

    /// L'historique d'une base (branche ou révision) et celui d'une tête.
    fn history_of(&self, base: &str) -> Option<Vec<Commit>> {
        if full_sha(base) {
            return self.history_at(base);
        }
        self.branches.get(&self.qualified(base)).cloned()
    }

    fn history_at(&self, sha: &str) -> Option<Vec<Commit>> {
        self.branches.values().find_map(|h| h.iter().position(|c| c.sha.eq_ignore_ascii_case(sha)).map(|at| h[..=at].to_vec()))
    }

    /// `base...tête` comme la forge : commits et fichiers de la tête absents de la base.
    pub fn compare_now(&self, base: &str, head_sha: &str) -> Option<Comparison> {
        let base_history = self.history_of(base)?;
        let head_history = self.history_at(head_sha)?;
        let common = base_history.iter().zip(head_history.iter()).take_while(|(a, b)| a.sha == b.sha).count();
        let ahead: Vec<&Commit> = head_history[common..].iter().collect();
        let mut files: Vec<String> = ahead.iter().flat_map(|c| c.files.iter().cloned()).collect();
        files.sort();
        files.dedup();
        Some(Comparison {
            base: base.into(),
            head_sha: head_sha.to_ascii_lowercase(),
            ahead_by: ahead.len() as u64,
            behind_by: (base_history.len() - common) as u64,
            commits: ahead.iter().map(|c| c.sha.clone()).collect(),
            files,
            complete: !self.faults.incomplete,
        })
    }

    /// Simule le squash confirmé d'US17 : un commit sur la base, branche source gardée.
    pub fn squash_merge(&mut self, number: u64, now_ms: i64) -> Option<SquashReceipt> {
        let pr = self.pr(number)?.clone();
        if pr.state != LayerState::Open {
            return None;
        }
        let head_sha = self.head_sha(&pr);
        let diff = self.compare_now(&pr.base_ref, &head_sha)?;
        let files: Vec<&str> = diff.files.iter().map(String::as_str).collect();
        let squash = self.commit(&files);
        let base_key = self.qualified(&pr.base_ref);
        let before = self.tip(&pr.base_ref)?;
        self.branches.get_mut(&base_key)?.push(squash.clone());
        self.pr_mut(number)?.state = LayerState::Merged { commit: Some(squash.sha.clone()) };
        self.effects.squashes += 1;
        self.log.push(format!("squash #{number}"));
        Some(SquashReceipt {
            pr: self.pr_ref(number),
            account: self.account.clone(),
            base_ref: pr.base_ref.clone(),
            base_sha_before: before,
            head_sha,
            merged_commit: squash.sha,
            merge_commit: None,
            path: SquashPath::Direct,
            source_ref: pr.head_ref.clone(),
            source_kept: true,
            at_ms: now_ms,
        })
    }

    /// Simule une réécriture faite par la personne hors d'Inser : les commits de `branch`
    /// postérieurs à `upstream` sont recopiés sur `onto`.
    pub fn rebase_outside(&mut self, branch: &str, upstream: &str, onto: &str) {
        let Some(history) = self.branches.get(&self.qualified(branch)).cloned() else { return };
        let Some(at) = history.iter().position(|c| c.sha.eq_ignore_ascii_case(upstream)) else { return };
        let own: Vec<Commit> = history[at + 1..].to_vec();
        let mut rebuilt = self.history_of(onto).unwrap_or_default();
        for commit in own {
            let files: Vec<&str> = commit.files.iter().map(String::as_str).collect();
            let copy = self.commit(&files);
            rebuilt.push(copy);
        }
        let key = self.qualified(branch);
        self.branches.insert(key, rebuilt);
        self.effects.outside_rewrites += 1;
    }

    fn reading(&self, scope: &StackScope, now_ms: i64) -> StackReading {
        let layers = self
            .prs
            .iter()
            .map(|p| LayerObs {
                pr: self.pr_ref(p.number),
                title: p.title.clone(),
                url: self.pr_ref(p.number).url(),
                state: p.state.clone(),
                draft: p.draft,
                base_ref: p.base_ref.clone(),
                base_sha: p.base_sha.clone(),
                head_ref: p.head_ref.clone(),
                head_sha: self.head_sha(p),
                head_owner: Some(p.head_owner.clone()),
                head_repo: Some(self.repo.clone()),
                verdict: if p.state == LayerState::Open { self.verdicts.get(&p.number).copied().unwrap_or(Verdict::Unknown) } else { Verdict::Unknown },
            })
            .collect();
        StackReading {
            scope: scope.clone(),
            account: self.account.clone(),
            default_branch: self.default_branch.clone(),
            layers,
            candidates: self
                .candidates
                .iter()
                .filter_map(|b| self.tip(b).map(|sha| ChildCandidate { head_ref: b.clone(), head_sha: sha }))
                .collect(),
            complete: !self.faults.incomplete,
            notes: Vec::new(),
            read_at_ms: now_ms,
        }
    }

    /// Applique un changement distant maintenant.
    pub fn apply(&mut self, change: Change) {
        match change {
            Change::PushCommit { branch, file } => self.push_commit(&branch, &file),
            Change::Account(account) => self.account = account,
            Change::Retarget { number, base_ref } => {
                let sha = self.tip(&base_ref).unwrap_or_default();
                if let Some(pr) = self.pr_mut(number) {
                    pr.base_ref = base_ref;
                    pr.base_sha = sha;
                }
            }
        }
    }

    fn refuse<T>(&mut self, why: &str) -> Result<T, String> {
        self.effects.refused += 1;
        self.log.push(format!("refused: {why}"));
        Err(why.into())
    }

    fn retarget(&mut self, request: &RetargetRequest) -> Result<(), String> {
        if !request.account.eq_ignore_ascii_case(&self.account) {
            return self.refuse("account");
        }
        let Some(pr) = self.pr(request.pr.number).filter(|_| request.pr.repo_key() == self.pr_ref(1).repo_key()).cloned() else {
            return self.refuse("unknown pull request");
        };
        if pr.state != LayerState::Open {
            return self.refuse("not open");
        }
        if !self.head_sha(&pr).eq_ignore_ascii_case(&request.expected_head_sha) {
            return self.refuse("head moved");
        }
        if pr.base_ref != request.expected_base_ref {
            return self.refuse("base moved");
        }
        let Some(sha) = self.tip(&request.to_base_ref) else {
            return self.refuse("unknown target");
        };
        if request.to_base_ref == pr.base_ref {
            return self.refuse("same target");
        }
        if let Some(pr) = self.pr_mut(request.pr.number) {
            pr.base_ref = request.to_base_ref.clone();
            pr.base_sha = sha;
        }
        self.effects.retargets += 1;
        self.log.push(format!("retarget #{} -> {}", request.pr.number, request.to_base_ref));
        Ok(())
    }

    fn create_child(&mut self, request: &ChildRequest) -> Result<u64, String> {
        if !request.account.eq_ignore_ascii_case(&self.account) {
            return self.refuse("account");
        }
        if !request.draft {
            return self.refuse("draft only");
        }
        let Some(parent) = self.pr(request.parent.number).cloned() else {
            return self.refuse("unknown parent");
        };
        if parent.state != LayerState::Open || parent.head_ref != request.base_ref || parent.head_owner != self.owner {
            return self.refuse("parent changed");
        }
        if !self.head_sha(&parent).eq_ignore_ascii_case(&request.expected_base_sha) {
            return self.refuse("parent head moved");
        }
        if !self.tip(&request.head_ref).is_some_and(|t| t.eq_ignore_ascii_case(&request.expected_head_sha)) {
            return self.refuse("head moved");
        }
        if self.prs.iter().any(|p| p.state == LayerState::Open && p.head_owner == self.owner && p.head_ref == request.head_ref) {
            return self.refuse("duplicate");
        }
        let number = self.prs.iter().map(|p| p.number).max().unwrap_or(0) + 1;
        self.open_pr(number, &request.head_ref, &request.base_ref, true);
        if let Some(pr) = self.pr_mut(number) {
            pr.title = request.title.clone();
        }
        self.candidates.retain(|c| *c != request.head_ref);
        self.effects.children += 1;
        self.log.push(format!("child #{number} on {}", request.base_ref));
        Ok(number)
    }
}

/// Le double, partagé.
#[derive(Clone)]
pub struct StackDouble(pub Arc<Mutex<World>>);

impl StackDouble {
    pub fn new(world: World) -> Self {
        Self(Arc::new(Mutex::new(world)))
    }

    pub fn with<T>(&self, f: impl FnOnce(&mut World) -> T) -> T {
        let mut world = self.0.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut world)
    }

    pub fn effects(&self) -> Effects {
        self.with(|w| w.effects.clone())
    }

    /// Trois couches A ← B ← C (C active), A en échec, une branche enfant proposée sur C.
    pub fn three(owner: &str, repo: &str, account: &str, [a, b, c]: [u64; 3]) -> Self {
        let mut w = World::new(owner, repo, account);
        w.branch("stack/a", "main", &[&["src/a.rs"], &["tests/a.rs"]]);
        w.branch("stack/b", "stack/a", &[&["src/b.rs"]]);
        w.branch("stack/c", "stack/b", &[&["src/c.rs"]]);
        w.branch("stack/d", "stack/c", &[&["src/d.rs"]]);
        w.open_pr(a, "stack/a", "main", false);
        w.open_pr(b, "stack/b", "stack/a", false);
        w.open_pr(c, "stack/c", "stack/b", false);
        w.set_verdict(a, Verdict::Failing);
        w.set_verdict(b, Verdict::Passing);
        w.set_verdict(c, Verdict::Passing);
        w.candidates.push("stack/d".into());
        Self::new(w)
    }

    /// La démonstration : la PR active `pr` est la couche C, A et B la précèdent.
    pub fn three_around(pr: &PrRef, account: &str) -> Self {
        let account = if login_ok(account) { account } else { "synth-user" };
        Self::three(&pr.owner, &pr.repo, account, [pr.number + 2, pr.number + 1, pr.number])
    }
}

#[async_trait]
impl StackForge for StackDouble {
    fn capabilities(&self) -> StackCapabilities {
        StackCapabilities { conditional_retarget: true, create_child: true }
    }

    async fn read(&self, scope: &StackScope, now_ms: i64) -> StackOutcome {
        self.with(|w| {
            if w.faults.unavailable {
                return StackOutcome::Unavailable("double: unavailable".into());
            }
            w.effects.reads += 1;
            if !w.account.eq_ignore_ascii_case(&scope.account) {
                return StackOutcome::AccountChanged(w.account.clone());
            }
            let reading = w.reading(scope, now_ms);
            if let Some((at, change)) = w.faults.after_read.clone() {
                if w.effects.reads == at {
                    w.apply(change);
                    w.faults.after_read = None;
                }
            }
            StackOutcome::Read(reading)
        })
    }

    async fn compare(&self, scope: &StackScope, base: &str, head_sha: &str) -> Result<Comparison, StackForgeError> {
        self.with(|w| {
            w.effects.compares += 1;
            if w.faults.unavailable || !scope.pr.repo_key().eq(&w.pr_ref(1).repo_key()) {
                return Err(StackForgeError::Unavailable("double: no comparison".into()));
            }
            w.compare_now(base, head_sha).ok_or_else(|| StackForgeError::Unavailable("double: unknown revision".into()))
        })
    }

    async fn retarget(&self, request: &RetargetRequest) -> Result<RetargetReply, StackForgeError> {
        self.with(|w| match w.retarget(request) {
            Ok(()) if w.faults.lose_reply => Err(StackForgeError::Lost("double: reply lost".into())),
            Ok(()) => Ok(RetargetReply::Retargeted),
            Err(why) => Ok(RetargetReply::Refused(why)),
        })
    }

    async fn create_child(&self, request: &ChildRequest) -> Result<ChildReply, StackForgeError> {
        self.with(|w| match w.create_child(request) {
            Ok(_) if w.faults.lose_reply => Err(StackForgeError::Lost("double: reply lost".into())),
            Ok(number) => Ok(ChildReply::Created { number }),
            Err(why) => Ok(ChildReply::Refused(why)),
        })
    }
}
