//! Les relectures de la fenêtre : leur état montré, leur départ, et le harness qui les sert.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::{App, AppContext as _, AsyncApp, Context, Entity, EventEmitter, Global, Task, WeakEntity};
use inser_core::session_panel::pr_ci::PrSize;

use super::*;
use crate::catalog::{folder_key, set_side, set_title};
use crate::harness::{
    Block, HarnessClient, OfflineStart, PermissionMode, Placement, Role, SendCall, StartCall, TaskCall, TaskState, TaskView, TurnFields, harness_client,
};
use crate::model_visibility::same_engine;
use crate::now_ms;
use crate::harness::JournalCall;
use crate::store::AgentsStore;
use crate::usage::{account_target, busiest, percent, usage_key, window_label};
use super::auto::{Hold, MOST, Rule, Rules};

const DIR: &str = "agent-review";
/// Entre deux lectures de l'état d'une session.
const LOOK: Duration = Duration::from_millis(700);
/// Attente d'un agent qu'on arrête.
const STOP_LIMIT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentReviewsEvent {
    /// Une relecture de cette PR a changé.
    Changed(String),
    /// Une relecture est finie : à annoncer si sa fenêtre n'est pas ouverte.
    Finished(Box<Review>),
}

/// GitHub, vu des relectures. Des lectures seulement.
pub trait Forge {
    fn pull(&self, pr: &PrRef, cx: &App) -> LocalBoxFuture<'static, Result<PrSnapshot, String>>;
    fn size(&self, pr: &PrSnapshot, cx: &App) -> LocalBoxFuture<'static, Option<PrSize>>;
}

/// Entre deux lectures des PR suivies par une règle.
const TICK: Duration = Duration::from_secs(60);

/// Ce que l'écran montre avant « Lancer ».
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub readers: Vec<Reader>,
    /// Pourquoi rien ne peut partir.
    pub refusal: Option<String>,
}

#[derive(Default)]
struct Shelf {
    /// La plus récente d'abord.
    reviews: Vec<Review>,
    dismissed: shelf::Dismissed,
    rules: Rules,
    /// Ce qui retient chaque PR suivie, par projet : lu à la dernière minute.
    holds: BTreeMap<String, Vec<(String, Hold)>>,
}

#[derive(Default)]
pub struct AgentReviews {
    root: Option<PathBuf>,
    profiles: HashMap<String, Shelf>,
    running: HashMap<String, Task<()>>,
    /// Relectures coupées par la fermeture d'Inser, dont les copies et les sessions restent à ranger.
    cut: Vec<(String, Review)>,
    forge: Option<Rc<dyn Forge>>,
    watch: Option<Task<()>>,
    /// Arrêts demandés : la conduite les lit avant chaque appel.
    stopping: BTreeSet<String>,
}

impl EventEmitter<AgentReviewsEvent> for AgentReviews {}

struct ReviewsGlobal(Entity<AgentReviews>);
impl Global for ReviewsGlobal {}

impl AgentReviews {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(global) = cx.try_global::<ReviewsGlobal>() {
            return global.0.clone();
        }
        let root = inser_ui::core::paths().local_data_dir.filter(|d| d.is_absolute()).map(|d| d.join(DIR));
        Self::install(cx, root)
    }

    /// Un magasin neuf, avec ce dossier (essais).
    pub fn install(cx: &mut App, root: Option<PathBuf>) -> Entity<Self> {
        let store = cx.new(|_| Self { root, ..Self::default() });
        cx.set_global(ReviewsGlobal(store.clone()));
        store
    }

    fn dir(&self, profile: &str) -> Option<PathBuf> {
        self.root.as_ref().filter(|_| crate::review::pr_review::valid_profile(profile)).map(|root| root.join(profile))
    }

    fn shelf(&mut self, profile: &str) -> &mut Shelf {
        if !self.profiles.contains_key(profile) {
            let (reviews, dismissed, cut) = self.dir(profile).map(|dir| shelf::open(&dir, now_ms())).unwrap_or_default();
            self.cut.extend(cut.into_iter().map(|review| (profile.to_string(), review)));
            let rules = self.dir(profile).map(|dir| shelf::rules(&dir)).unwrap_or_default();
            self.profiles.insert(profile.to_string(), Shelf { reviews, dismissed, rules, holds: BTreeMap::new() });
        }
        self.profiles.get_mut(profile).expect("profil ouvert")
    }

    /// La dernière relecture d'une PR.
    pub fn latest(&mut self, profile: &str, pr: &PrRef, cx: &mut Context<Self>) -> Option<Review> {
        let key = pr.key();
        let found = self.shelf(profile).reviews.iter().find(|r| r.key() == key).cloned();
        self.sweep(cx);
        found
    }

    /// La dernière relecture finie d'une PR : une suivante, coupée ou en échec, n'efface pas ses remarques.
    pub fn last_ready(&mut self, profile: &str, pr: &PrRef) -> Option<Review> {
        let key = pr.key();
        self.shelf(profile).reviews.iter().find(|r| r.key() == key && r.stage == Stage::Ready).cloned()
    }

    /// Arrête les agents restés au travail sans fenêtre, puis retire leurs copies. La fiche n'est
    /// écrite « interrompue » qu'après : coupé de nouveau, le rangement recommence.
    fn sweep(&mut self, cx: &mut Context<Self>) {
        let connected = AgentsStore::try_global(cx).filter(|s| s.read(cx).connected).map(|s| (s.read(cx).draft_profile(), s.read(cx).is_bash()));
        let (Some((profile, bash)), Some(core)) = (connected, cx.try_global::<inser_ui::core::CoreHandle>().map(|c| c.0.clone())) else { return };
        let Some(dir) = self.dir(&profile) else { return };
        for (_, mut review) in self.cut.extract_if(.., |(of, _)| *of == profile).collect::<Vec<_>>() {
            let (client, terrain) = (harness_client(cx), Local { core: core.clone(), dir: dir.clone(), kernel: !bash });
            let (profile, dir) = (profile.clone(), dir.clone());
            cx.spawn(async move |this, cx| {
                for task in review.sessions.values() {
                    // Déjà finie ou inconnue de l'hôte : rien à arrêter.
                    let _ = client.stop(TaskCall::new(task)).await;
                    let _ = client.close(TaskCall::new(task)).await;
                }
                review.kept = terrain.clear(&review).await;
                let _ = this.update(cx, |s, cx| s.keep(&profile, &dir, &review, cx));
            }).detach();
        }
    }

    /// Les moteurs qui peuvent relire, et ce qui l'empêche.
    pub fn offer(cx: &App) -> Offer {
        let Some(store) = AgentsStore::try_global(cx) else {
            return Offer { readers: Vec::new(), refusal: Some(tr("Inser is still starting.", "Inser démarre encore.").into()) };
        };
        let store = store.read(cx);
        let readers: Vec<Reader> = store.rewrite_engines().into_iter().map(|e| Reader { engine: e.id.clone(), name: e.name.clone() }).collect();
        let refusal = if !store.connected {
            Some(tr("Connect the harness to review.", "Connecte le harness pour relire."))
        } else if store.session_protocols.offline_session_protocol != Some(1) || !store.rooted_starts {
            Some(tr("Update the harness to review offline.", "Mets à jour le harness pour relire hors ligne."))
        } else if readers.is_empty() {
            Some(tr("Connect Codex or Claude Code to review.", "Connecte Codex ou Claude Code pour relire."))
        } else {
            None
        };
        Offer { readers, refusal: refusal.map(str::to_string) }
    }

    /// Le vérificateur conseillé : l'autre moteur, sinon le même dans une session neuve.
    pub fn second(readers: &[Reader], first: &str) -> Option<Reader> {
        readers.iter().find(|r| same_engine(&r.engine) != same_engine(first)).or_else(|| readers.iter().find(|r| r.engine == first)).cloned()
    }

    /// Lance une relecture de la tête montrée. Déjà une en cours sur cette PR : la rend, sans rien lancer.
    pub fn begin(
        &mut self, main: &str, repo: &str, pr: &PrSnapshot, reviewer: Reader, checker: Reader, cx: &mut Context<Self>,
    ) -> Result<String, String> {
        self.depart(main, repo, pr, reviewer, checker, false, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn depart(
        &mut self, main: &str, repo: &str, pr: &PrSnapshot, reviewer: Reader, checker: Reader, automatic: bool, cx: &mut Context<Self>,
    ) -> Result<String, String> {
        if let Some(why) = Self::offer(cx).refusal {
            return Err(why);
        }
        let store = AgentsStore::global(cx);
        let profile = store.read(cx).draft_profile();
        let dir = self.dir(&profile).ok_or_else(|| tr("No local data folder.", "Aucun dossier de données locales.").to_string())?;
        let core = cx.try_global::<inser_ui::core::CoreHandle>().map(|c| c.0.clone())
            .ok_or_else(|| tr("Inser is still starting.", "Inser démarre encore.").to_string())?;
        if let Some(active) = self.latest(&profile, &pr.pr, cx).filter(|r| r.stage.active()) {
            return Ok(active.id);
        }
        let id = format!("r-{}", crate::harness::client::fresh_task_id().trim_start_matches("desk-"));
        let review = Review {
            id: id.clone(), main: main.into(), pr: pr.pr.clone(), repo: repo.into(), target_ref: pr.base_ref.clone(),
            head: pr.head_sha.to_ascii_lowercase(), base: None, reviewer, checker, stage: Stage::Preparing, error: None, unchecked: None,
            sessions: BTreeMap::new(), remarks: Vec::new(), left_out: 0, unread: Vec::new(), rules: false, kept: Vec::new(),
            started_ms: now_ms(), ended_ms: None, tokens: None, automatic, pull: Some(pr.clone()),
        };
        shelf::save(&dir, &review)?;
        self.shelf(&profile).reviews.insert(0, review.clone());
        let bash = store.read(cx).is_bash();
        let client = harness_client(cx);
        let terrain: Box<dyn Terrain> = if client.mock().is_some() && super::demo::asked() {
            Box::new(super::demo::Demo { dir: dir.clone() })
        } else {
            Box::new(Local { core, dir: dir.clone(), kernel: !bash })
        };
        let marks = self.shelf(&profile).dismissed.get(&review.key()).cloned().unwrap_or_default();
        let task = cx.spawn(async move |this, cx| {
            let desk = Harness { client, bash, cx: cx.clone(), main: review.main.clone(), read: Rc::default(), reviews: this.clone(), id: review.id.clone() };
            let id = review.id.clone();
            let mut keep = {
                let (this, mut cx, dir, profile, id) = (this.clone(), cx.clone(), dir.clone(), profile.clone(), id.clone());
                move |review: &Review| this.update(&mut cx, |s, cx| { s.keep(&profile, &dir, review, cx); !s.stopping.contains(&id) }).unwrap_or(false)
            };
            let mut done = conduct(review, &desk, &*terrain, &marks, &crate::harness::client::fresh_task_id, &mut keep).await;
            done.ended_ms = Some(now_ms());
            let _ = this.update(cx, |s, cx| {
                s.stopping.remove(&id);
                s.keep(&profile, &dir, &done, cx);
                s.running.remove(&id);
                s.settle(&profile, &dir, &done);
                cx.emit(AgentReviewsEvent::Finished(Box::new(done)));
            });
        });
        self.running.insert(id.clone(), task);
        cx.emit(AgentReviewsEvent::Changed(pr.pr.key()));
        cx.notify();
        Ok(id)
    }

    fn keep(&mut self, profile: &str, dir: &Path, review: &Review, cx: &mut Context<Self>) {
        let mut review = review.clone();
        let shelf = self.shelf(profile);
        if let Some(known) = shelf.reviews.iter_mut().find(|r| r.id == review.id) {
            *known = review.clone();
        }
        if let Err(why) = shelf::save(dir, &review) {
            review.error.get_or_insert(why);
        }
        cx.emit(AgentReviewsEvent::Changed(review.key()));
        cx.notify();
    }

    /// Demande l'arrêt : l'attente en cours arrête son tour, puis la conduite range les copies.
    pub fn stop(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.running.contains_key(id) && self.stopping.insert(id.to_string()) {
            cx.notify();
        }
    }

    pub fn set_forge(&mut self, forge: Rc<dyn Forge>) {
        self.forge = Some(forge);
    }

    pub fn forge(&self) -> Option<Rc<dyn Forge>> {
        self.forge.clone()
    }

    /// Tokens d'une relecture, en moyenne sur les dix dernières finies.
    pub fn average_tokens(&mut self, profile: &str) -> Option<u64> {
        let spent: Vec<u64> = self.shelf(profile).reviews.iter().filter(|r| r.stage == Stage::Ready).filter_map(|r| r.tokens).take(10).collect();
        (!spent.is_empty()).then(|| spent.iter().sum::<u64>() / spent.len() as u64)
    }

    /// Le compte qui servira ce moteur, et ce qu'il a déjà consommé : la fenêtre la plus entamée.
    pub fn account(store: &AgentsStore, engine: &str) -> (String, Option<(String, f64)>) {
        let account = store.account_on(engine, None);
        let name = account.map_or_else(|| tr("CLI sign-in", "Login du CLI").to_string(), |a| crate::settings::setup::account_name(&a.account));
        let described = store.settings_engines().iter().find(|e| same_engine(&e.id) == same_engine(engine));
        let used = described.and_then(|e| {
            let ids = [account.map(|a| a.account.id.as_str()), Some("cli"), None];
            ids.into_iter().find_map(|id| store.usage.get(&usage_key(&account_target(e, id)))?.view.as_ref())
        }).and_then(|view| busiest(&view.windows, now_ms()));
        (name, used.map(|(window, used)| (tr_format!("{} used over {}", "{} utilisés sur {}", percent(used), window_label(&window)), used)))
    }

    /// La PR a bougé depuis cette relecture : la place actuelle de la remarque, si ses lignes tiennent.
    pub fn follow(&self, profile: &str, review: &Review, index: usize, head: &str, cx: &App) -> LocalBoxFuture<'static, Result<Option<NoteAnchor>, String>> {
        let core = cx.try_global::<inser_ui::core::CoreHandle>().map(|c| c.0.clone());
        match (self.dir(profile), core, review.remarks.get(index)) {
            (Some(dir), Some(core), Some(remark)) => Local { core, dir, kernel: false }.follow(review, &remark.checked, head),
            _ => async { Err(tr("Inser is still starting.", "Inser démarre encore.").into()) }.boxed_local(),
        }
    }

    // ---------- automatique ----------

    pub fn rules(&mut self, profile: &str) -> Vec<(Rule, Vec<(String, Hold)>)> {
        let shelf = self.shelf(profile);
        shelf.rules.projects.iter().map(|(key, rule)| (rule.clone(), shelf.holds.get(key).cloned().unwrap_or_default())).collect()
    }

    pub fn rule(&mut self, profile: &str, folder: &str) -> Option<Rule> {
        self.shelf(profile).rules.projects.get(&folder_key(folder)).cloned()
    }

    /// Active ou coupe la règle d'un projet. La réactiver lève aussi sa pause.
    pub fn set_rule(&mut self, profile: &str, folder: &str, reviewer: Option<String>, on: bool, cx: &mut Context<Self>) -> Result<(), String> {
        let dir = self.dir(profile).ok_or_else(|| tr("No local data folder.", "Aucun dossier de données locales.").to_string())?;
        let shelf = self.shelf(profile);
        let mut rules = shelf.rules.clone();
        let key = folder_key(folder);
        if on {
            let rule = rules.projects.entry(key).or_default();
            (rule.folder, rule.failures) = (folder.to_string(), 0);
            rule.reviewer = reviewer.or(rule.reviewer.take());
        } else {
            rules.projects.remove(&key);
            shelf.holds.remove(&key);
        }
        if rules.projects.is_empty() {
            rules.heads.clear();
        }
        shelf::save_rules(&dir, &rules)?;
        shelf.rules = rules;
        self.watch(cx);
        cx.notify();
        Ok(())
    }

    /// Une relecture automatique finie compte pour la pause de son projet.
    fn settle(&mut self, profile: &str, dir: &Path, done: &Review) {
        let key = folder_key(&crate::derive::session_project(done.repo.clone()));
        let shelf = self.shelf(profile);
        let Some(rule) = shelf.rules.projects.get_mut(&key).filter(|_| done.automatic) else { return };
        match done.stage {
            Stage::Failed => rule.failures += 1,
            Stage::Ready => rule.failures = 0,
            _ => return,
        }
        let _ = shelf::save_rules(dir, &shelf.rules);
    }

    /// Tient la boucle des règles, une seule fois. Sans règle, elle ne lit rien.
    pub fn watch(&mut self, cx: &mut Context<Self>) {
        if self.watch.is_some() {
            return;
        }
        self.watch = Some(cx.spawn(async move |this, cx| loop {
            let Ok(asked) = this.update(cx, |s, cx| s.asked(cx)) else { return };
            for (task, pr, read) in asked {
                let snapshot = read.await;
                if this.update(cx, |s, cx| s.consider(&task, &pr, snapshot, cx)).is_err() {
                    return;
                }
            }
            cx.background_executor().timer(TICK).await;
        }));
    }

    /// Les PR à relire cette minute : celles des sessions montrées d'un projet qui a une règle, les plus
    /// récentes d'abord.
    #[allow(clippy::type_complexity)]
    fn asked(&mut self, cx: &mut Context<Self>) -> Vec<(String, PrRef, LocalBoxFuture<'static, Result<PrSnapshot, String>>)> {
        let (Some(store), Some(forge)) = (AgentsStore::try_global(cx), self.forge.clone()) else { return Vec::new() };
        let store = store.read(cx);
        let profile = store.draft_profile();
        if !store.connected || self.shelf(&profile).rules.projects.is_empty() {
            return Vec::new();
        }
        let mut tasks: Vec<_> = store.listed_tasks().into_iter().filter(|t| !crate::derive::is_loose(&t.task_id, &t.repo)).collect();
        tasks.sort_by_key(|t| std::cmp::Reverse(crate::derive::created_at(&t.task_id)));
        let mut seen = BTreeSet::new();
        let mut asked = Vec::new();
        for task in tasks {
            let project = folder_key(&crate::derive::session_project(task.repo.clone()));
            if !self.shelf(&profile).rules.projects.contains_key(&project) {
                continue;
            }
            let Ok(links) = store.pr_links(&task.task_id, cx) else { continue };
            let open = links.last.iter().filter(|s| s.state == "OPEN").map(|s| &s.pr);
            // Une PR gardée, sauf si la dernière lecture l'a vue fermée.
            let kept = links.links.iter().map(|l| &l.pr).filter(|pr| links.last.iter().all(|s| !s.pr.same(pr) || s.state == "OPEN"));
            for pr in kept.chain(open) {
                if asked.len() < MOST && seen.insert(pr.key()) {
                    asked.push((task.task_id.clone(), pr.clone(), forge.pull(pr, cx)));
                }
            }
        }
        for holds in self.shelf(&profile).holds.values_mut() {
            holds.retain(|(pr, _)| asked.iter().any(|(_, a, _)| a.label() == *pr));
        }
        asked
    }

    fn consider(&mut self, task: &str, pr: &PrRef, read: Result<PrSnapshot, String>, cx: &mut Context<Self>) {
        // Une lecture manquée ne dit rien de la PR : la suivante est dans une minute.
        let (Ok(now), Some(store)) = (read, AgentsStore::try_global(cx)) else { return };
        let (profile, repo) = {
            let store = store.read(cx);
            (store.draft_profile(), store.tasks.get(task).map(|t| t.repo.clone()))
        };
        let (Some(repo), Some(dir)) = (repo, self.dir(&profile)) else { return };
        let project = folder_key(&crate::derive::session_project(repo.clone()));
        let Some(rule) = self.shelf(&profile).rules.projects.get(&project).cloned() else { return };
        let readers = Self::offer(cx).readers;
        let reader = rule.reviewer.as_deref().and_then(|e| readers.iter().find(|r| same_engine(&r.engine) == same_engine(e))).or(readers.first()).cloned();
        let checker = reader.as_ref().and_then(|r| Self::second(&readers, &r.engine));
        let quota = [&reader, &checker].into_iter().flatten().filter_map(|r| Self::account(store.read(cx), &r.engine).1.map(|(_, used)| used)).reduce(f64::max);
        let shelf = self.shelf(&profile);
        let (mut seen, hold) = super::auto::decide(&rule, shelf.rules.heads.get(&pr.key()), &now, quota, now_ms());
        let known = shelf.reviews.iter().any(|r| r.key() == pr.key() && r.head == seen.head);
        let mut hold = hold;
        if hold.is_none() && known {
            // Déjà relue à la main à ce commit.
            (seen.done, hold) = (true, Some(Hold::Known));
        }
        let mut rules = shelf.rules.clone();
        if let (None, Some(reader), Some(checker)) = (hold, reader, checker) {
            // Une relecture en cours sur cette PR : attendre qu'elle finisse, sans la compter.
            if !shelf.reviews.iter().any(|r| r.key() == pr.key() && r.stage.active()) && self.depart(task, &repo, &now, reader, checker, true, cx).is_ok() {
                seen.done = true;
                hold = Some(Hold::Known);
                if let Some(rule) = rules.projects.get_mut(&project) {
                    rule.ran(now_ms());
                }
            }
        }
        rules.heads.insert(pr.key(), seen);
        let shelf = self.shelf(&profile);
        let holds = shelf.holds.entry(project).or_default();
        holds.retain(|(of, _)| *of != pr.label());
        holds.extend(hold.map(|hold| (pr.label(), hold)));
        if rules != shelf.rules {
            let _ = shelf::save_rules(&dir, &rules);
            shelf.rules = rules;
        }
        cx.notify();
    }

    pub fn is_stopping(&self, id: &str) -> bool {
        self.stopping.contains(id)
    }

    /// Note ce qui est fait d'une remarque. « Écarter » vaut pour les relectures suivantes de la PR.
    pub fn choose(&mut self, profile: &str, id: &str, index: usize, choice: Option<Choice>, cx: &mut Context<Self>) -> Result<(), String> {
        let dir = self.dir(profile).ok_or_else(|| tr("No local data folder.", "Aucun dossier de données locales.").to_string())?;
        let shelf = self.shelf(profile);
        let Some(review) = shelf.reviews.iter_mut().find(|r| r.id == id) else { return Ok(()) };
        let Some(remark) = review.remarks.get_mut(index) else { return Ok(()) };
        remark.choice = choice;
        let (key, mark) = (review.pr.key(), remark.checked.mark.clone());
        let marks = shelf.dismissed.entry(key.clone()).or_default();
        let changed = if choice == Some(Choice::Dismissed) { marks.insert(mark) } else { marks.remove(&mark) };
        shelf::save(&dir, review)?;
        if changed {
            shelf::save_dismissed(&dir, &mut shelf.dismissed)?;
        }
        cx.emit(AgentReviewsEvent::Changed(key));
        cx.notify();
        Ok(())
    }
}

/// Le harness réel. La session est rattachée à celle de la PR et rangée dès son départ : aucune
/// liste ne la montre.
struct Harness {
    client: HarnessClient,
    bash: bool,
    cx: AsyncApp,
    main: String,
    /// Dernier tour rendu, par session : son repos ne vaut pas réponse au tour suivant.
    read: Rc<RefCell<HashMap<String, Option<i64>>>>,
    reviews: WeakEntity<AgentReviews>,
    id: String,
}

impl Desk for Harness {
    fn stopped(&self) -> bool {
        self.reviews.read_with(&self.cx, |s, _| s.stopping.contains(&self.id)).unwrap_or(true)
    }

    fn start(&self, d: Departure) -> LocalBoxFuture<'static, Result<(), String>> {
        let (client, cx, main) = (self.client.clone(), self.cx.clone(), self.main.clone());
        async move {
            let task = d.task.clone();
            cx.update(|cx| AgentsStore::global(cx).update(cx, |s, cx| s.hold_review_session(&task, &main, &d, cx)));
            let call = OfflineStart {
                start: StartCall {
                    consigne: d.text, task_id: d.task, repo: d.repo, engine: d.engine, placement: Placement::Folder,
                    permission_mode: PermissionMode::Plan, attachments: vec![], model: None, effort: None, fast: None, account: None,
                    instance: None, workers: None, system: None, system_digest: None, origin: None, attended: None,
                },
                extra_directories: d.extra, root_attribution: crate::harness::ROOT_ATTRIBUTION_PROTOCOL, offline: true, idempotency_key: d.key,
            };
            let mut answer = client.start_offline(&call).await;
            // Une réponse perdue se redemande une fois : la clé rend la même session.
            if answer.as_ref().is_err_and(|e| crate::thread::mission::lost_answer(e)) {
                answer = client.start_offline(&call).await;
            }
            if answer? {
                return Ok(());
            }
            let _ = client.stop(TaskCall::new(&task)).await;
            let _ = client.close(TaskCall::new(&task)).await;
            Err(tr(
                "The harness did not confirm an offline session. The review was stopped.",
                "Le harness n'a pas confirmé une session hors ligne. La relecture est arrêtée.",
            ).into())
        }.boxed_local()
    }

    fn answer(&self, task: &str) -> LocalBoxFuture<'static, Result<String, String>> {
        let (client, bash, cx, task, read) = (self.client.clone(), self.bash, self.cx.clone(), task.to_string(), self.read.clone());
        let (reviews, id) = (self.reviews.clone(), self.id.clone());
        async move {
            let started = std::time::Instant::now();
            let mut absent = 0;
            let mut stopped: Option<std::time::Instant> = None;
            loop {
                cx.background_executor().timer(LOOK).await;
                let state = cx.update(|cx| AgentsStore::global(cx).read(cx).tasks.get(&task).map(|t| (t.state, t.error.clone())));
                if stopped.is_none() && reviews.read_with(&cx, |s, _| s.stopping.contains(&id)).unwrap_or(true) {
                    stopped = Some(std::time::Instant::now());
                    let _ = client.stop(TaskCall::new(&task)).await;
                    continue;
                }
                if let Some(since) = stopped {
                    // Laisser l'agent lâcher ses fichiers avant de retirer les copies, sans l'attendre sans fin.
                    if !matches!(state, Some((TaskState::Running | TaskState::Starting, _))) || since.elapsed() > STOP_LIMIT {
                        return Err(tr("Stopped.", "Arrêtée.").into());
                    }
                    continue;
                }
                match state {
                    Some((TaskState::Idle, _)) => {
                        absent = 0;
                        let entries = if bash { client.bash_transcript(&task).await? } else { client.transcript(TaskCall::new(&task)).await? };
                        let turn = last_turn(&entries);
                        if read.borrow().get(&task).is_none_or(|seen| *seen != turn) {
                            read.borrow_mut().insert(task.clone(), turn);
                            return Ok(last_words(&entries));
                        }
                    }
                    Some((TaskState::Failed | TaskState::Closed, why)) => {
                        return Err(why.unwrap_or_else(|| tr("The session ended before its answer.", "La session s'est fermée avant sa réponse.").into()));
                    }
                    // Le lien tombe : la liste se vide. Laisser le temps d'une reconnexion.
                    None if absent > 60 => return Err(tr("The harness is no longer connected.", "Le harness n'est plus connecté.").into()),
                    None => absent += 1,
                    Some(_) => absent = 0,
                }
                if started.elapsed() > SESSION_LIMIT {
                    let _ = client.stop(TaskCall::new(&task)).await;
                    return Err(tr("Stopped after 20 minutes without an answer.", "Arrêtée après 20 minutes sans réponse.").into());
                }
            }
        }.boxed_local()
    }

    fn again(&self, task: &str, key: String, text: String) -> LocalBoxFuture<'static, Result<(), String>> {
        let call = SendCall {
            turn: TurnFields { consigne: text, permission_mode: Some(PermissionMode::Plan), ..TurnFields::default() },
            idempotency_key: Some(key), task_id: task.into(), ..SendCall::default()
        };
        self.client.send(call).boxed_local()
    }

    fn spent(&self, task: &str) -> LocalBoxFuture<'static, Option<u64>> {
        let call = JournalCall { limit: 200, kind: Some("budget.usage".into()), task_id: Some(task.into()), ..Default::default() };
        let read = if self.bash { self.client.bash_journal(call) } else { self.client.journal(call) };
        read.map(|events| tokens(&events.ok()?.iter().map(|e| (e.seq, &e.payload)).collect::<Vec<_>>())).boxed_local()
    }

    fn close(&self, task: &str) -> LocalBoxFuture<'static, ()> {
        self.client.close(TaskCall::new(task)).map(|_| ()).boxed_local()
    }
}

/// Kernel compte toute la session dans son dernier relevé (`tokens`), Bash chaque appel par modèle.
pub(super) fn tokens(events: &[(i64, &serde_json::Map<String, serde_json::Value>)]) -> Option<u64> {
    if let Some(total) = events.iter().filter_map(|(seq, p)| Some((*seq, p.get("tokens")?.as_u64()?))).max_by_key(|(seq, _)| *seq) {
        return Some(total.1);
    }
    let counts = ["input", "cacheRead", "cacheWrite", "cacheWriteLong", "output"];
    let models = events.iter().filter_map(|(_, p)| p.get("models")?.as_array()).flatten();
    let spent: Vec<u64> = models.map(|m| counts.iter().filter_map(|c| m[*c].as_u64()).sum()).collect();
    (!spent.is_empty()).then(|| spent.iter().sum())
}

fn last_turn(entries: &[crate::harness::Entry]) -> Option<i64> {
    entries.iter().filter_map(|e| e.turn).max()
}

/// Le texte de l'agent dans son dernier tour. Claude peut rendre le sien comme un plan.
fn last_words(entries: &[crate::harness::Entry]) -> String {
    let turn = last_turn(entries);
    let texts = entries.iter().filter(|e| e.role == Role::Assistant && e.turn == turn).flat_map(|e| &e.content).filter_map(|b| match b {
        Block::Text { text } | Block::Plan { text } => Some(text.as_str()),
        _ => None,
    });
    texts.collect::<Vec<_>>().join("\n\n")
}

impl AgentsStore {
    /// Inscrit la session avant son départ : la fenêtre ne suit que celles qu'elle connaît. Rattachée à
    /// celle de la PR et rangée : ni liste, ni Board, ni palette, ni chat latéral ne la montrent.
    fn hold_review_session(&mut self, task: &str, main: &str, d: &Departure, cx: &mut Context<Self>) {
        self.catalog = set_title(&set_side(&self.catalog, task, Some(main)), task, Some(&d.title));
        self.catalog.entry(task.to_string()).or_default().archived = Some(now_ms());
        self.tasks.entry(task.to_string()).or_insert_with(|| TaskView {
            task_id: task.into(), repo: d.repo.clone(), engine: d.engine.clone(), account: None, instance: d.engine.clone(), isolation: None,
            state: TaskState::Starting, error: None,
        });
        self.changed(cx);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use gpui_kit::TestAppContext;
    use serde_json::json;

    use super::*;
    use crate::harness::mock::{MockHarness, MockOptions};
    use crate::harness::{Update, set_harness_client};

    const TASK: &str = "desk-1-abc";

    fn status(state: TaskState) -> Update {
        serde_json::from_value(json!({ "type": "status", "taskId": TASK, "state": state })).unwrap()
    }

    fn departure() -> Departure {
        Departure { task: TASK.into(), title: "Relecture de o/p#7".into(), engine: "codex".into(), repo: "/copie/base".into(), extra: vec!["/copie/head".into()], text: "Relis.".into(), key: "review:r:review".into() }
    }

    /// Un harness qui répond `offline`, et le fil qu'il rend.
    fn desk(offline: bool, bash: bool, thread: Arc<Mutex<serde_json::Value>>, cx: &mut TestAppContext) -> (Harness, Entity<AgentsStore>, MockHarness) {
        let mock = MockHarness::new(MockOptions::instant());
        mock.set_override("harness_start", Some(Arc::new(move |args, _| Box::pin(async move {
            assert_eq!((&args["offline"], &args["permissionMode"], &args["placement"]), (&json!(true), &json!("plan"), &json!("folder")));
            Ok(if offline { json!({ "taskId": TASK, "offline": true }) } else { json!({ "taskId": TASK }) })
        }))));
        mock.set_override("harness_transcript", Some(Arc::new(move |_, _| { let thread = thread.lock().unwrap().clone(); Box::pin(async move { Ok(thread) }) })));
        cx.update(|cx| {
            crate::persist::set_storage(cx, crate::persist::Storage::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store.clone());
            let reviews = AgentReviews::install(cx, None);
            let desk = Harness { client: harness_client(cx), bash, cx: cx.to_async(), main: "desk-m".into(), read: Rc::default(), reviews: reviews.downgrade(), id: "r-1".into() };
            (desk, store, mock)
        })
    }

    fn said(turn: i64, text: &str) -> serde_json::Value {
        json!({ "seq": turn * 10, "tsMs": 1, "turn": turn, "role": "assistant", "content": [{ "type": "text", "text": text }] })
    }

    /// Une session que la fenêtre n'inscrit pas ne reçoit aucun état : sa réponse n'arrivait jamais.
    #[gpui_kit::test]
    async fn la_session_est_suivie_sans_etre_montree_et_chaque_tour_rend_sa_reponse(cx: &mut TestAppContext) {
        suivre(false, cx).await;
    }

    /// Bash rend ses entrées sans `seq` ni heure.
    #[gpui_kit::test]
    async fn sous_bash_le_fil_se_lit_dans_son_format(cx: &mut TestAppContext) {
        suivre(true, cx).await;
    }

    async fn suivre(bash: bool, cx: &mut TestAppContext) {
        let said = |turn: i64, text: &str| {
            let mut row = said(turn, text);
            if bash {
                row.as_object_mut().unwrap().retain(|k, _| k != "seq" && k != "tsMs");
            }
            row
        };
        let thread = Arc::new(Mutex::new(json!([said(1, "un")])));
        let (desk, store, _) = desk(true, bash, thread.clone(), cx);
        desk.start(departure()).await.unwrap();
        store.update(cx, |s, cx| s.on_update(status(TaskState::Idle), cx));
        store.read_with(cx, |s, _| {
            assert!(s.tasks.contains_key(TASK) && s.listed_tasks().is_empty());
            assert_eq!(s.title_of(TASK), "Relecture de o/p#7");
        });
        let first = desk.answer(TASK);
        cx.executor().advance_clock(LOOK);
        assert_eq!(first.await.unwrap(), "un");
        // Le repos du premier tour n'est pas la réponse du second.
        let mut second = desk.answer(TASK);
        cx.executor().advance_clock(LOOK * 2);
        cx.run_until_parked();
        assert!(futures::poll!(&mut second).is_pending());
        *thread.lock().unwrap() = json!([said(1, "un"), said(2, "deux")]);
        cx.executor().advance_clock(LOOK * 2);
        assert_eq!(second.await.unwrap(), "deux");
    }

    /// « Arrêter » arrête le tour, puis attend que l'agent ait fini, sans rendre sa réponse coupée.
    #[gpui_kit::test]
    async fn un_arret_coupe_le_tour_en_cours(cx: &mut TestAppContext) {
        let (desk, store, mock) = desk(true, false, Arc::new(Mutex::new(json!([said(1, "coup")]))), cx);
        desk.start(departure()).await.unwrap();
        store.update(cx, |s, cx| s.on_update(status(TaskState::Running), cx));
        let mut answer = desk.answer(TASK);
        assert!(futures::poll!(&mut answer).is_pending() && !desk.stopped());
        cx.update(|cx| AgentReviews::global(cx).update(cx, |s, _| s.stopping.insert("r-1".into())));
        for _ in 0..3 {
            cx.executor().advance_clock(LOOK);
            assert!(futures::poll!(&mut answer).is_pending());
        }
        assert_eq!(mock.calls_to("harness_stop").len(), 1);
        store.update(cx, |s, cx| s.on_update(status(TaskState::Idle), cx));
        cx.executor().advance_clock(LOOK);
        assert!(answer.await.is_err() && desk.stopped());
    }

    #[test]
    fn les_tokens_se_lisent_dans_les_deux_formats() {
        let map = |v: serde_json::Value| v.as_object().unwrap().clone();
        let (a, b) = (map(json!({ "tokens": 900, "added": { "tokens": 900 } })), map(json!({ "tokens": 2_500, "added": { "tokens": 1_600 } })));
        assert_eq!(tokens(&[(9, &b), (4, &a)]), Some(2_500));
        let bash = map(json!({ "models": [{ "model": "x", "input": 10, "cacheRead": 200, "output": 5 }, { "model": "y", "output": 1 }] }));
        assert_eq!(tokens(&[(1, &bash), (2, &bash)]), Some(432));
        assert_eq!(tokens(&[(1, &map(json!({})))]), None);
    }

    struct Github(Rc<RefCell<Vec<String>>>);

    impl Forge for Github {
        fn pull(&self, pr: &PrRef, _: &App) -> LocalBoxFuture<'static, Result<PrSnapshot, String>> {
            self.0.borrow_mut().push(pr.label());
            async { Err("hors ligne".to_string()) }.boxed_local()
        }
        fn size(&self, _: &PrSnapshot, _: &App) -> LocalBoxFuture<'static, Option<PrSize>> {
            async { None }.boxed_local()
        }
    }

    /// Une règle ne lit que les PR ouvertes des sessions montrées de son projet, et se garde.
    #[gpui_kit::test]
    fn une_regle_ne_lit_que_son_projet(cx: &mut TestAppContext) {
        let (_, store, _) = desk(true, false, Arc::default(), cx);
        let root = tempfile::tempdir().unwrap();
        let read = Rc::new(RefCell::new(Vec::new()));
        let pull = |n: u64, state: &str| -> PrSnapshot {
            serde_json::from_value(json!({
                "pr": { "host": "github.com", "owner": "o", "repo": "p", "number": n }, "url": format!("https://github.com/o/p/pull/{n}"), "title": "t", "state": state, "baseRef": "main",
                "headRef": "f", "headSha": "45d8fb122a5c213192fac91280202a962f7c64e1", "headOwner": "o", "account": "a", "observedAtMs": 1,
            })).unwrap()
        };
        cx.update(|cx| {
            store.update(cx, |s, cx| {
                s.connected = true;
                for (n, repo, state) in [(1, "/dev/projet", "OPEN"), (2, "/dev/autre", "OPEN"), (3, "/dev/projet", "MERGED")] {
                    let id = format!("desk-179600000000{n}-aaaaaa");
                    s.tasks.insert(id.clone(), serde_json::from_value(json!({ "taskId": id, "repo": repo, "engine": "claude", "state": "closed" })).unwrap());
                    s.choose_pr(&id, &pull(n, state), inser_core::session_panel::pr_link::LinkOrigin::Manual, cx).unwrap();
                }
            });
            let reviews = AgentReviews::install(cx, Some(root.path().into()));
            reviews.update(cx, |r, cx| {
                r.set_forge(Rc::new(Github(read.clone())));
                assert!(r.asked(cx).is_empty(), "sans règle, rien n'est lu");
                let profile = store.read(cx).draft_profile();
                r.set_rule(&profile, "/dev/Projet/", Some("codex".into()), true, cx).unwrap();
                assert_eq!(r.asked(cx).len(), 1);
                assert_eq!(*read.borrow(), ["o/p#1"]);
            });
            // Une relance la retrouve ; la couper oublie tout.
            let again = AgentReviews::install(cx, Some(root.path().into()));
            again.update(cx, |r, cx| {
                let profile = store.read(cx).draft_profile();
                assert_eq!(r.rule(&profile, "/dev/projet").unwrap().reviewer.as_deref(), Some("codex"));
                r.set_rule(&profile, "/dev/projet", None, false, cx).unwrap();
                assert!(r.rules(&profile).is_empty());
            });
        });
    }

    #[gpui_kit::test]
    async fn sans_confirmation_hors_ligne_la_session_est_arretee_et_fermee(cx: &mut TestAppContext) {
        let (desk, _, mock) = desk(false, false, Arc::default(), cx);
        assert!(desk.start(departure()).await.is_err());
        assert_eq!((mock.calls_to("harness_stop").len(), mock.calls_to("harness_close").len()), (1, 1));
    }
}
