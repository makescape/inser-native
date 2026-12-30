//! Double de recette US17 : une forge en mémoire, sans commande, sans réseau ni compte.
//!
//! Compilé pour les tests et sous la feature `automation` ; sélectionnable par l'application
//! seulement avec `INSER_HARNESS=mock` et `INSER_RECETTE_SQUASH=us17` ([`super::squash_forge`]).
//!
//! La PR synthétique `acme/app#12` porte trois commits sur `inser/task-a`, au-dessus de `main`.
//! La forge applique ses propres règles à chaque mutation, sous un seul verrou : compte et droit,
//! PR ouverte, file obligatoire, squash permis, révision des règles, tête **et** base attendues,
//! fusionnabilité, contrôles sur la tête, revues et résolutions. Un squash ajoute un seul commit à
//! la cible (parent : l'ancienne pointe, arbre : celui de la tête) et laisse la source intacte.
//! Les lectures et les mutations sont journalisées séparément ; les effets sont comptés.

use std::sync::Mutex;

use async_trait::async_trait;

use super::*;
use crate::session_panel::pr_link::FORGE_HOST;

/// Un commit synthétique.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub sha: String,
    pub parents: Vec<String>,
    pub tree: String,
    pub message: String,
}

/// Où la réponse d'une mutation se perd.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loss {
    /// La demande n'arrive pas : aucun effet.
    BeforeEffect,
    /// L'effet a lieu, l'accusé est perdu.
    AfterEffect,
}

/// Pannes injectées, chacune consommée une fois.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Faults {
    /// Une nouvelle tête arrive juste après la prochaine lecture (avant la mutation).
    pub move_head_after_observe: bool,
    /// La base avance juste après la prochaine lecture.
    pub move_base_after_observe: bool,
    /// Le squash est interdit côté forge juste après la prochaine lecture (nouvelle révision).
    pub forbid_squash_after_observe: bool,
    pub lose_reply: Option<Loss>,
    /// Les prochaines lectures échouent.
    pub fail_observe: u32,
    /// Les prochaines lectures d'une PR fusionnée la montrent encore ouverte, comme GitHub juste
    /// après un PUT accepté (cohérence différée).
    pub stale_after_merge: u32,
}

/// L'état de la forge.
#[derive(Clone, Debug)]
pub struct World {
    pub account: String,
    pub pr: PrRef,
    pub title: String,
    pub open: bool,
    pub merged: Option<String>,
    pub draft: bool,
    pub source_ref: String,
    /// Les commits de la PR, du plus ancien à la tête.
    pub source: Vec<Commit>,
    pub source_exists: bool,
    pub base_ref: String,
    /// L'historique de la cible, de la racine à la pointe.
    pub target: Vec<Commit>,
    pub mergeable: Mergeability,
    pub reviews: Gate,
    pub threads: Gate,
    pub checks: Gate,
    /// Les contrôles portent sur la tête courante (sinon sur la précédente).
    pub checks_on_head: bool,
    pub rules: RulesView,
    pub permission: Permission,
    pub caps: Capabilities,
    pub message_configurable: bool,
    /// Entrées de la file : (PR, tête). D'autres PR peuvent précéder.
    pub queue: Vec<(String, String)>,
    pub faults: Faults,
    pub reads: Vec<String>,
    pub mutations: Vec<String>,
    /// Effets réels (commits ajoutés à la cible, inscriptions en file).
    pub effects: u32,
    serial: u32,
}

fn sha(n: u32, salt: char) -> String {
    let head = format!("{n:08x}");
    format!("{head}{}", salt.to_string().repeat(32))
}

impl World {
    fn next(&mut self, salt: char) -> String {
        self.serial += 1;
        sha(self.serial, salt)
    }

    pub fn head(&self) -> &Commit {
        self.source.last().expect("la PR a des commits")
    }

    pub fn tip(&self) -> &Commit {
        self.target.last().expect("la cible a des commits")
    }

    /// Une nouvelle tête poussée sur la source.
    pub fn push_head(&mut self) -> String {
        let parent = self.head().sha.clone();
        let sha = self.next('c');
        let n = self.source.len() + 1;
        self.source.push(Commit { sha: sha.clone(), parents: vec![parent], tree: format!("tree-src-{n}"), message: format!("commit {n}") });
        self.checks_on_head = false;
        self.checks = Gate::Pending;
        sha
    }

    /// Un autre commit arrive sur la cible.
    pub fn advance_base(&mut self) -> String {
        let parent = self.tip().sha.clone();
        let sha = self.next('b');
        self.target.push(Commit { sha: sha.clone(), parents: vec![parent], tree: "tree-base-2".into(), message: "other change".into() });
        sha
    }

    /// Le squash devient interdit (nouvelle révision des règles).
    pub fn forbid_squash(&mut self) {
        self.rules.squash = Allowance::Forbidden;
        self.rules.revision = format!("{}-forbid", self.rules.revision);
    }

    fn view(&self) -> ForgeView {
        let head = self.head();
        let tested = if self.checks_on_head {
            Some(head.sha.clone())
        } else {
            self.source.iter().rev().nth(1).map(|c| c.sha.clone())
        };
        let body = self.source.iter().map(|c| format!("* {}", c.message)).collect::<Vec<_>>().join("\n");
        ForgeView {
            host: FORGE_HOST.into(),
            account: self.account.clone(),
            pr: self.pr.clone(),
            state: match &self.merged {
                Some(commit) => RemoteState::Merged {
                    commit: commit.clone(),
                    parents: self.target.iter().find(|c| &c.sha == commit).map(|c| c.parents.clone()).unwrap_or_default(),
                },
                None if self.open => RemoteState::Open,
                None => RemoteState::Closed,
            },
            draft: self.draft,
            head_sha: head.sha.clone(),
            head_ref: self.source_ref.clone(),
            source_exists: self.source_exists,
            base_ref: self.base_ref.clone(),
            base_sha: self.tip().sha.clone(),
            commits: self.source.len() as u32,
            mergeable: self.mergeable,
            reviews: self.reviews,
            threads: self.threads,
            checks: ChecksView { gate: self.checks, tested_sha: tested },
            rules: self.rules.clone(),
            permission: self.permission,
            message: SquashMessage { title: format!("{} (#{})", self.title, self.pr.number), body, configurable: self.message_configurable },
            lab: None,
            queue: self
                .queue
                .iter()
                .position(|(pr, _)| *pr == self.pr.key())
                .map(|at| QueueEntry { head_sha: self.queue[at].1.clone(), position: Some(at as u32 + 1) }),
        }
    }

    /// Les règles de la forge, vérifiées au moment même de la mutation.
    fn guard(&self, account: &str, head: &str, base: &str, method: &str, rules_revision: &str, queue: bool) -> Result<(), ForgeRefusal> {
        if !account.eq_ignore_ascii_case(&self.account) || self.permission != Permission::Allowed {
            return Err(ForgeRefusal::Forbidden);
        }
        if !self.open || self.merged.is_some() || self.draft {
            return Err(ForgeRefusal::NotMergeable);
        }
        if method != STRATEGY || self.rules.squash != Allowance::Allowed || !self.rules.unknown.is_empty() {
            return Err(ForgeRefusal::SquashNotAllowed);
        }
        if rules_revision != self.rules.revision {
            return Err(ForgeRefusal::RulesChanged);
        }
        match (self.rules.queue, queue) {
            (Requirement::Required, false) => return Err(ForgeRefusal::QueueRequired),
            (Requirement::NotRequired, true) => return Err(ForgeRefusal::Other("no merge queue on this branch".into())),
            (Requirement::Unknown, _) => return Err(ForgeRefusal::Other("rules unavailable".into())),
            _ => {}
        }
        if head != self.head().sha {
            return Err(ForgeRefusal::HeadMismatch);
        }
        if base != self.tip().sha {
            return Err(ForgeRefusal::BaseMismatch);
        }
        let ready = self.mergeable == Mergeability::Mergeable
            && self.checks == Gate::Satisfied
            && self.checks_on_head
            && self.reviews == Gate::Satisfied
            && self.threads == Gate::Satisfied;
        if !ready {
            return Err(ForgeRefusal::NotMergeable);
        }
        Ok(())
    }

    /// Un seul commit sur la cible : parent l'ancienne pointe, arbre celui de la tête.
    fn squash(&mut self, title: Option<&str>, body: Option<&str>) -> String {
        let view = self.view();
        let tree = self.head().tree.clone();
        let parent = self.tip().sha.clone();
        let sha = self.next('d');
        let message = format!("{}\n\n{}", title.unwrap_or(&view.message.title), body.unwrap_or(&view.message.body));
        self.target.push(Commit { sha: sha.clone(), parents: vec![parent], tree, message });
        self.merged = Some(sha.clone());
        self.open = false;
        self.effects += 1;
        sha
    }
}

/// La forge de recette.
pub struct RecetteForge {
    world: Mutex<World>,
}

impl RecetteForge {
    /// `acme/app#12` : trois commits admissibles, lus par `synth-user`, squash direct garanti.
    pub fn three_commits() -> Self {
        let root = Commit { sha: sha(1, 'a'), parents: vec![], tree: "tree-base-1".into(), message: "initial".into() };
        let mut source = Vec::new();
        let mut parent = root.sha.clone();
        for n in 1..=3u32 {
            let commit = Commit { sha: sha(n + 1, 'c'), parents: vec![parent.clone()], tree: format!("tree-src-{n}"), message: format!("commit {n}") };
            parent = commit.sha.clone();
            source.push(commit);
        }
        Self {
            world: Mutex::new(World {
                account: "synth-user".into(),
                pr: PrRef::github("acme", "app", 12).expect("PR synthétique"),
                title: "Session acme".into(),
                open: true,
                merged: None,
                draft: false,
                source_ref: "inser/task-a".into(),
                source,
                source_exists: true,
                base_ref: "main".into(),
                target: vec![root],
                mergeable: Mergeability::Mergeable,
                reviews: Gate::Satisfied,
                threads: Gate::Satisfied,
                checks: Gate::Satisfied,
                checks_on_head: true,
                rules: RulesView { revision: "rules-1".into(), squash: Allowance::Allowed, queue: Requirement::NotRequired, unknown: vec![] },
                permission: Permission::Allowed,
                caps: Capabilities { conditional_head: true, atomic_base: true, queue_squash_head: true, configurable_message: true },
                message_configurable: true,
                queue: Vec::new(),
                faults: Faults::default(),
                reads: Vec::new(),
                mutations: Vec::new(),
                effects: 0,
                serial: 10,
            }),
        }
    }

    /// La même PR derrière une file de fusion obligatoire, une autre PR devant.
    pub fn with_queue() -> Self {
        let forge = Self::three_commits();
        forge.with(|w| {
            w.rules.queue = Requirement::Required;
            w.rules.revision = "rules-queue-1".into();
            w.queue.push(("github.com/acme/app#7".into(), sha(99, 'e')));
        });
        forge
    }

    /// Lit ou modifie l'état sous le verrou.
    pub fn with<T>(&self, f: impl FnOnce(&mut World) -> T) -> T {
        f(&mut self.world.lock().expect("verrou de la forge de recette"))
    }

    /// La file avance : les PR devant passent, puis la nôtre est fusionnée en squash si la forge
    /// l'admet encore. Rend le commit créé.
    pub fn land_queue(&self) -> Option<String> {
        self.with(|w| {
            let key = w.pr.key();
            let at = w.queue.iter().position(|(pr, _)| *pr == key)?;
            w.queue.drain(..at);
            let (_, head) = w.queue.remove(0);
            if head != w.head().sha {
                return None;
            }
            w.mutations.push(format!("queue:land head={head}"));
            Some(w.squash(None, None))
        })
    }
}

#[async_trait]
impl SquashForge for RecetteForge {
    fn capabilities(&self) -> Capabilities {
        self.with(|w| w.caps)
    }

    /// US66 · La tête seule, une lecture journalisée ; aucune panne ni dérive programmée.
    async fn read_head(&self, scope: &SquashScope) -> Result<HeadRead, HeadReadError> {
        self.with(|w| {
            w.reads.push(format!("head {}", scope.pr.key()));
            if !scope.pr.same(&w.pr) {
                return Err(ForgeError::Unavailable("not found".into()).into());
            }
            let view = w.view();
            Ok(HeadRead {
                head_sha: view.head_sha,
                head_ref: view.head_ref,
                base_ref: view.base_ref,
                open: view.state == RemoteState::Open,
                draft: view.draft,
                wait_ms: None,
            })
        })
    }

    async fn observe(&self, scope: &SquashScope) -> Result<ForgeView, ForgeError> {
        self.with(|w| {
            w.reads.push(format!("observe {}", scope.pr.key()));
            if w.faults.fail_observe > 0 {
                w.faults.fail_observe -= 1;
                return Err(ForgeError::Unavailable("connection dropped".into()));
            }
            if !scope.pr.same(&w.pr) {
                return Err(ForgeError::Unavailable("not found".into()));
            }
            let view = if w.merged.is_some() && w.faults.stale_after_merge > 0 {
                w.faults.stale_after_merge -= 1;
                let mut stale = w.clone();
                (stale.merged, stale.open) = (None, true);
                stale.view()
            } else {
                w.view()
            };
            if std::mem::take(&mut w.faults.move_head_after_observe) {
                w.push_head();
            }
            if std::mem::take(&mut w.faults.move_base_after_observe) {
                w.advance_base();
            }
            if std::mem::take(&mut w.faults.forbid_squash_after_observe) {
                w.forbid_squash();
            }
            Ok(view)
        })
    }

    async fn merge_squash(&self, request: &MergeRequest) -> Result<MergeReply, ForgeError> {
        self.with(|w| {
            w.mutations.push(format!(
                "merge method={} head={} base={}",
                request.merge_method, request.expected_head_sha, request.expected_base_sha
            ));
            if w.faults.lose_reply == Some(Loss::BeforeEffect) {
                w.faults.lose_reply = None;
                return Err(ForgeError::Lost("connection reset".into()));
            }
            if !request.pr.same(&w.pr) {
                return Ok(MergeReply::Refused(ForgeRefusal::Other("not found".into())));
            }
            if let Err(refusal) = w.guard(&request.account, &request.expected_head_sha, &request.expected_base_sha, request.merge_method, &request.rules_revision, false) {
                return Ok(MergeReply::Refused(refusal));
            }
            let commit = w.squash(request.commit_title.as_deref(), request.commit_message.as_deref());
            if w.faults.lose_reply == Some(Loss::AfterEffect) {
                w.faults.lose_reply = None;
                return Err(ForgeError::Lost("connection reset".into()));
            }
            Ok(MergeReply::Merged { commit })
        })
    }

    async fn enqueue_squash(&self, request: &QueueRequest) -> Result<QueueReply, ForgeError> {
        self.with(|w| {
            w.mutations.push(format!(
                "enqueue method={} head={} base={}",
                request.merge_method, request.expected_head_sha, request.expected_base_sha
            ));
            if w.faults.lose_reply == Some(Loss::BeforeEffect) {
                w.faults.lose_reply = None;
                return Err(ForgeError::Lost("connection reset".into()));
            }
            if !request.pr.same(&w.pr) {
                return Ok(QueueReply::Refused(ForgeRefusal::Other("not found".into())));
            }
            if let Err(refusal) = w.guard(&request.account, &request.expected_head_sha, &request.expected_base_sha, request.merge_method, &request.rules_revision, true) {
                return Ok(QueueReply::Refused(refusal));
            }
            let key = w.pr.key();
            if w.queue.iter().any(|(pr, _)| *pr == key) {
                return Ok(QueueReply::Refused(ForgeRefusal::Other("already queued".into())));
            }
            w.queue.push((key, request.expected_head_sha.clone()));
            w.effects += 1;
            let position = w.queue.len() as u32;
            if w.faults.lose_reply == Some(Loss::AfterEffect) {
                w.faults.lose_reply = None;
                return Err(ForgeError::Lost("connection reset".into()));
            }
            Ok(QueueReply::Queued { position: Some(position) })
        })
    }
}
