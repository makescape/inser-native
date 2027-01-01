//! Les relectures de la fenêtre : leur état montré, leur départ, et le harness qui les sert.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::{App, AppContext as _, AsyncApp, Context, Entity, EventEmitter, Global, Subscription, Task, WeakEntity};
use inser_core::session_panel::pr_ci::PrSize;

use super::*;
use crate::catalog::{folder_key, set_side, set_title};
use crate::defaults::TaskDefaultsStore;
use crate::harness::{
    Block, HarnessClient, OfflineStart, PermissionMode, Placement, Role, SendCall, StartCall, TaskCall, TaskState, TaskView, TurnFields, harness_client,
};
use crate::model_choice::selected_model;
use crate::model_visibility::{ModelVisibilityStore, hidden_with_retired, same_engine, visible_models};
use crate::now_ms;
use crate::harness::JournalCall;
use crate::store::{AgentsEvent, AgentsStore, HarnessLink, catalog_key};
use crate::usage::{account_target, busiest, percent, usage_key, window_label};
use super::auto::{Hold, MOST, Rule, Rules, Seen};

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
    /// La note posée dans la revue publique pour une remarque (relecture, rang). Comme ce brouillon, elle
    /// ne survit pas à Inser.
    notes: HashMap<(String, usize), String>,
    forge: Option<Rc<dyn Forge>>,
    watch: Option<Task<()>>,
    ready: Option<Subscription>,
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
    pub fn latest(&mut self, profile: &str, pr: &PrRef) -> Option<Review> {
        let key = pr.key();
        self.shelf(profile).reviews.iter().find(|r| r.key() == key).cloned()
    }

    /// Cette relecture en cours est conduite par un autre Inser : lui seul peut l'arrêter.
    pub fn elsewhere(&self, review: &Review) -> bool {
        review.stage.active() && !self.running.contains_key(&review.id)
    }

    /// La dernière relecture finie d'une PR : une suivante, coupée ou en échec, n'efface pas ses remarques.
    pub fn last_ready(&mut self, profile: &str, pr: &PrRef) -> Option<Review> {
        let key = pr.key();
        self.shelf(profile).reviews.iter().find(|r| r.key() == key && r.stage == Stage::Ready).cloned()
    }

    /// Relit les relectures en cours d'un autre Inser : il a pu les finir, ou s'arrêter sans le faire.
    fn reread(&mut self, profile: &str, cx: &mut Context<Self>) {
        let Some(dir) = self.dir(profile) else { return };
        let mut away: Vec<Review> = self.shelf(profile).reviews.iter().filter(|r| r.stage.active()).cloned().collect();
        away.retain(|r| self.elsewhere(r));
        for known in away {
            let (review, left) = shelf::look(&dir, known, now_ms());
            if left {
                self.cut.push((profile.to_string(), review.clone()));
            }
            self.show(profile, review, cx);
        }
    }

    /// Le ménage d'un profil connecté, sans attendre qu'une PR soit ouverte.
    fn tidy(&mut self, cx: &mut Context<Self>) {
        let Some(store) = AgentsStore::try_global(cx).filter(|s| s.read(cx).connected) else { return };
        let profile = store.read(cx).draft_profile();
        self.reread(&profile, cx);
        self.sweep(cx);
    }

    /// Arrête les agents restés au travail sans fenêtre, puis retire leurs copies. La fiche n'est
    /// écrite « interrompue » qu'après : coupé de nouveau, le rangement recommence. Un Inser en
    /// consultation seule n'y touche pas, et le verrou est tenu jusqu'au bout.
    fn sweep(&mut self, cx: &mut Context<Self>) {
        let connected = AgentsStore::try_global(cx).filter(|s| s.read(cx).connected && s.read(cx).read_only_service().is_none())
            .map(|s| (s.read(cx).draft_profile(), s.read(cx).is_bash()));
        let (Some((profile, bash)), Some(core)) = (connected, cx.try_global::<inser_ui::core::CoreHandle>().map(|c| c.0.clone())) else { return };
        let Some(dir) = self.dir(&profile) else { return };
        for (_, mut review) in self.cut.extract_if(.., |(of, _)| *of == profile).collect::<Vec<_>>() {
            let Ok(held) = shelf::hold(&dir, &review.id) else {
                // Un autre Inser la range : son résultat se lira à la minute suivante.
                self.cut.push((profile.clone(), review));
                continue;
            };
            if let Some(done) = shelf::record(&dir, &review.id).filter(|r| !r.stage.active()) {
                self.show(&profile, done, cx);
                continue;
            }
            let (client, terrain) = (harness_client(cx), Local { core: core.clone(), dir: dir.clone(), kernel: !bash });
            let (profile, dir) = (profile.clone(), dir.clone());
            cx.spawn(async move |this, cx| {
                let _held = held;
                for task in review.sessions.values() {
                    // Déjà finie ou inconnue de l'hôte : rien à arrêter.
                    let _ = client.stop(TaskCall::new(task)).await;
                    let _ = client.close(TaskCall::new(task)).await;
                }
                review.kept = terrain.clear(&review).await;
                let _ = this.update(cx, |s, cx| { let _ = s.keep(&profile, &dir, &review, cx); });
            }).detach();
        }
    }

    /// Les moteurs qui peuvent relire, et ce qui l'empêche.
    pub fn offer(cx: &mut App) -> Offer {
        let Some(store) = AgentsStore::try_global(cx) else {
            return Offer { readers: Vec::new(), refusal: Some(tr("Inser is still starting.", "Inser démarre encore.").into()) };
        };
        let engines: Vec<_> = store.read(cx).rewrite_engines().into_iter().map(|e| (e.id.clone(), e.name.clone())).collect();
        let readers: Vec<Reader> = engines.into_iter().map(|(engine, name)| Reader { model: Self::model(&store, &engine, cx), engine, name }).collect();
        let store = store.read(cx);
        let refusal = if !store.connected {
            Some(tr("Connect the harness to review.", "Connecte le harness pour relire.").to_string())
        } else if let Some(why) = store.read_only_service() {
            Some(why.to_string())
        } else if store.session_protocols.offline_session_protocol != Some(1) || !store.rooted_starts {
            Some(tr("Update the harness to review offline.", "Mets à jour le harness pour relire hors ligne.").to_string())
        } else if let Some(why) = store.policy_block() {
            Some(why)
        } else if readers.is_empty() {
            Some(store.rewrite_lock().unwrap_or_else(|| tr("Connect Codex or Claude Code to review.", "Connecte Codex ou Claude Code pour relire.").to_string()))
        } else {
            None
        };
        Offer { readers, refusal }
    }

    /// Le modèle qu'aurait une nouvelle session de ce moteur : celui des réglages s'il est de lui, sinon le premier
    /// montré. Le nommer au départ fait dire vrai à l'écran, quel que soit le défaut du harness.
    fn model(store: &Entity<AgentsStore>, engine: &str, cx: &mut App) -> Option<ReaderModel> {
        let models = store.read(cx).models.get(&catalog_key(engine, None)).cloned().unwrap_or_default();
        let defaults = TaskDefaultsStore::global(cx).read(cx).defaults.clone();
        let hidden = ModelVisibilityStore::global(cx).read(cx).hidden_of(engine).map(<[String]>::to_vec);
        let chosen = defaults.model.filter(|_| defaults.engine.is_some_and(|e| same_engine(&e) == same_engine(engine)));
        let found = match chosen.as_deref().and_then(|id| selected_model(&models, id)) {
            Some(model) => Some(model.clone()),
            // Un modèle précis que le catalogue ne nomme pas : le premier de la liste peut coûter davantage.
            None if chosen.as_deref().is_some_and(|id| id.starts_with("claude-")) => return chosen.map(|id| ReaderModel { name: id.clone(), id }),
            None => visible_models(&models, Some(&hidden_with_retired(&models, hidden.as_deref(), crate::model_age::today())), None).into_iter().next(),
        };
        found.map(|m| ReaderModel { id: m.id, name: m.name })
    }

    /// Demande les catalogues des relecteurs : sans eux, aucun modèle ne se montre ni ne se nomme.
    pub fn read_models(cx: &mut App) {
        let Some(store) = AgentsStore::try_global(cx).filter(|s| s.read(cx).connected) else { return };
        let engines: Vec<String> = store.read(cx).rewrite_engines().into_iter().map(|e| e.id.clone()).collect();
        store.update(cx, |s, cx| engines.iter().for_each(|engine| s.load_models(engine, false, None, cx).detach()));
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
        // Choisi avant que la règle change, un moteur ne part pas.
        if let Some(why) = [&reviewer, &checker].into_iter().find_map(|r| store.read(cx).engine_lock(&r.engine, None)) {
            return Err(why);
        }
        let profile = store.read(cx).draft_profile();
        let dir = self.dir(&profile).ok_or_else(|| tr("No local data folder.", "Aucun dossier de données locales.").to_string())?;
        let core = cx.try_global::<inser_ui::core::CoreHandle>().map(|c| c.0.clone())
            .ok_or_else(|| tr("Inser is still starting.", "Inser démarre encore.").to_string())?;
        self.reread(&profile, cx);
        if let Some(active) = self.latest(&profile, &pr.pr).filter(|r| r.stage.active()) {
            return Ok(active.id);
        }
        let id = format!("r-{}", crate::harness::client::fresh_task_id().trim_start_matches("desk-"));
        let review = Review {
            id: id.clone(), main: main.into(), pr: pr.pr.clone(), repo: repo.into(), target_ref: pr.base_ref.clone(),
            head: pr.head_sha.to_ascii_lowercase(), base: None, reviewer, checker, stage: Stage::Preparing, error: None, unchecked: None,
            sessions: BTreeMap::new(), remarks: Vec::new(), left_out: 0, unread: Vec::new(), rules: false, kept: Vec::new(),
            started_ms: now_ms(), ended_ms: None, tokens: None, automatic, pull: Some(pr.clone()),
        };
        // Avant la fiche : dès qu'elle se lit, un autre Inser sait que cette relecture vit.
        let held = shelf::hold(&dir, &id)?;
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
            let _held = held;
            let desk = Harness { client, bash, cx: cx.clone(), main: review.main.clone(), read: Rc::default(), reviews: this.clone(), id: review.id.clone() };
            let id = review.id.clone();
            let mut keep = {
                let (this, mut cx, dir, profile, id) = (this.clone(), cx.clone(), dir.clone(), profile.clone(), id.clone());
                move |review: &Review| this.update(&mut cx, |s, cx| s.keep(&profile, &dir, review, cx).map(|()| !s.stopping.contains(&id))).unwrap_or(Ok(false))
            };
            let mut done = conduct(review, &desk, &*terrain, &marks, &crate::harness::client::fresh_task_id, &mut keep).await;
            done.ended_ms = Some(now_ms());
            let _ = this.update(cx, |s, cx| {
                s.stopping.remove(&id);
                // Un échec se lit sur la fiche ; sur le disque, l'étape d'avant se rangera au prochain lancement.
                let _ = s.keep(&profile, &dir, &done, cx);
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

    /// Garde une étape sur le disque, puis la montre. Non gardée, elle dit pourquoi et l'appelant n'avance pas.
    fn keep(&mut self, profile: &str, dir: &Path, review: &Review, cx: &mut Context<Self>) -> Result<(), String> {
        let (saved, mut review) = (shelf::save(dir, review), review.clone());
        if let Err(why) = &saved {
            review.error.get_or_insert_with(|| why.clone());
        }
        self.show(profile, review, cx);
        saved
    }

    fn show(&mut self, profile: &str, review: Review, cx: &mut Context<Self>) {
        let Some(known) = self.shelf(profile).reviews.iter_mut().find(|r| r.id == review.id).filter(|known| **known != review) else { return };
        let key = review.key();
        *known = review;
        cx.emit(AgentReviewsEvent::Changed(key));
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
        self.set_rule_from(profile, folder, reviewer, on, None, cx)
    }

    /// `shown` : la PR sous les yeux de l'utilisateur. Son commit est celui d'avant la règle, tout autre est nouveau,
    /// même poussé dans la seconde qui suit. Les autres PR du projet se lisent aussitôt ; celles lues il y a peu gardent
    /// ce commit-là, car cette lecture peut manquer. Plus ancienne, une lecture ferait relire ce qui était déjà poussé.
    pub fn set_rule_from(
        &mut self, profile: &str, folder: &str, reviewer: Option<String>, on: bool, shown: Option<&PrSnapshot>, cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let dir = self.dir(profile).ok_or_else(|| tr("No local data folder.", "Aucun dossier de données locales.").to_string())?;
        let key = folder_key(folder);
        let mut recent = Self::read_lately(&key, cx);
        let shelf = self.shelf(profile);
        let mut rules = shelf.rules.clone();
        if on {
            let rule = rules.projects.entry(key).or_default();
            (rule.folder, rule.failures) = (folder.to_string(), 0);
            rule.reviewer = reviewer.or(rule.reviewer.take());
            // La première lecture de chaque PR fait foi : celle montrée, puis la plus récente des sessions.
            recent.sort_by_key(|pr| std::cmp::Reverse(pr.observed_at_ms));
            for pr in shown.into_iter().chain(&recent) {
                rule.heads.entry(pr.pr.key()).or_insert_with(|| Seen { head: pr.head_sha.to_ascii_lowercase(), at_ms: now_ms(), done: true });
            }
        } else {
            rules.projects.remove(&key);
            shelf.holds.remove(&key);
        }
        shelf::save_rules(&dir, &rules)?;
        shelf.rules = rules;
        if on {
            // Une boucle neuve lit tout de suite : un commit poussé avant le prochain tour passerait pour ancien.
            self.watch = None;
        }
        self.watch(cx);
        cx.notify();
        Ok(())
    }

    /// Les PR de ce projet lues depuis moins de [`super::auto::STEADY_MS`].
    fn read_lately(project: &str, cx: &mut Context<Self>) -> Vec<PrSnapshot> {
        let Some(store) = AgentsStore::try_global(cx) else { return Vec::new() };
        let store = store.read(cx);
        let tasks = store.listed_tasks().into_iter().filter(|t| folder_key(&crate::derive::session_project(t.repo.clone())) == project);
        let last = tasks.filter_map(|t| store.pr_links(&t.task_id, cx).ok()).flat_map(|links| links.last.clone());
        last.filter(|pr| now_ms().saturating_sub(pr.observed_at_ms) < super::auto::STEADY_MS).collect()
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

    /// Tient la boucle du ménage et des règles, une seule fois. Sans règle, elle ne lit aucune PR.
    pub fn watch(&mut self, cx: &mut Context<Self>) {
        if self.watch.is_some() {
            return;
        }
        // Dès la connexion : un agent resté au travail consomme jusqu'à son arrêt.
        self.ready = AgentsStore::try_global(cx).map(|store| cx.subscribe(&store, |s, _, event, cx| {
            if matches!(event, AgentsEvent::LinkChanged(HarnessLink::Ready)) {
                s.tidy(cx);
            }
        }));
        self.watch = Some(cx.spawn(async move |this, cx| loop {
            let Ok(asked) = this.update(cx, |s, cx| { s.tidy(cx); s.asked(cx) }) else { return };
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
        let profile = store.read(cx).draft_profile();
        if !store.read(cx).connected || store.read(cx).read_only_service().is_some() || self.shelf(&profile).rules.projects.is_empty() {
            return Vec::new();
        }
        Self::read_models(cx);
        let store = store.read(cx);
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
        let (mut seen, hold) = super::auto::decide(&rule, rule.heads.get(&pr.key()), &now, quota, now_ms());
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
        if let Some(rule) = rules.projects.get_mut(&project) {
            rule.heads.insert(pr.key(), seen);
        }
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

    /// La note que cette remarque a posée dans le brouillon de revue publique.
    pub fn note(&self, id: &str, index: usize) -> Option<&str> {
        self.notes.get(&(id.to_string(), index)).map(String::as_str)
    }

    pub fn noted(&mut self, id: &str, index: usize, note: String) {
        self.notes.insert((id.to_string(), index), note);
    }

    /// Note ce qui est fait d'une remarque. « Écarter » vaut pour les relectures suivantes de la PR.
    pub fn choose(&mut self, profile: &str, id: &str, index: usize, choice: Option<Choice>, cx: &mut Context<Self>) -> Result<(), String> {
        let dir = self.dir(profile).ok_or_else(|| tr("No local data folder.", "Aucun dossier de données locales.").to_string())?;
        let shelf = self.shelf(profile);
        let Some(review) = shelf.reviews.iter_mut().find(|r| r.id == id) else { return Ok(()) };
        let Some(remark) = review.remarks.get_mut(index) else { return Ok(()) };
        remark.choice = choice;
        let left = review.shown().filter(|(i, _)| *i != index).map(|(_, r)| &r.checked);
        let (key, trace) = (review.pr.key(), review.remarks[index].checked.dismissal(left));
        let marks = shelf.dismissed.entry(key.clone()).or_default();
        let remark = &mut review.remarks[index];
        let changed = if choice == Some(Choice::Dismissed) {
            remark.hidden_by.push(trace.clone());
            marks.insert(trace)
        } else {
            let (before, lifted) = (marks.len(), std::mem::take(&mut remark.hidden_by));
            // Une fiche d'avant ne dit pas ce qui l'écarte : son empreinte, telle que gardée alors.
            marks.retain(|known| !lifted.contains(known) && *known != remark.checked.mark);
            marks.len() != before
        };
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
                    permission_mode: PermissionMode::Plan, attachments: vec![], model: d.model, effort: None, fast: None, account: None,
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
        Departure { task: TASK.into(), title: "Relecture de o/p#7".into(), engine: "codex".into(), model: Some("gpt-6.1-sol".into()), repo: "/copie/base".into(), extra: vec!["/copie/head".into()], text: "Relis.".into(), key: "review:r:review".into() }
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

    fn pull(n: u64, head: &str) -> PrSnapshot {
        serde_json::from_value(json!({
            "pr": { "host": "github.com", "owner": "o", "repo": "p", "number": n }, "url": format!("https://github.com/o/p/pull/{n}"), "title": "t", "state": "OPEN", "baseRef": "main",
            "headRef": "f", "headSha": head.repeat(40), "headOwner": "o", "account": "a", "observedAtMs": 1,
        })).unwrap()
    }

    /// Une relecture au travail, telle qu'un Inser la laisse sur le disque.
    fn working() -> Review {
        serde_json::from_value(json!({
            "id": "r-9", "main": "desk-m", "pr": { "host": "github.com", "owner": "o", "repo": "p", "number": 7 }, "repo": "/absent", "targetRef": "main",
            "head": "a".repeat(40), "reviewer": { "engine": "codex", "name": "Codex" }, "checker": { "engine": "claude", "name": "Claude Code" }, "stage": "reviewing",
            "sessions": { "review": TASK }, "remarks": [], "leftOut": 0, "unread": [], "rules": false, "kept": [], "startedMs": now_ms(),
        })).unwrap()
    }

    /// Un profil connecté, une relecture au travail sur son disque, et la boucle partie avant la connexion.
    fn left_behind(root: &Path, writer: bool, cx: &mut TestAppContext) -> (Entity<AgentReviews>, Entity<AgentsStore>, MockHarness, PathBuf) {
        cx.executor().allow_parking();
        let (_, store, mock) = desk(true, false, Arc::default(), cx);
        let dir = root.join("kernel");
        shelf::save(&dir, &working()).unwrap();
        let reviews = cx.update(|cx| {
            let core = inser_core::Core::new(inser_core::Paths { data_dir: None, local_data_dir: None }).unwrap();
            cx.set_global(inser_ui::core::CoreHandle(Arc::new(core)));
            let reviews = AgentReviews::install(cx, Some(root.into()));
            reviews.update(cx, |r, cx| r.watch(cx));
            reviews
        });
        cx.run_until_parked();
        assert!(mock.calls_to("harness_stop").is_empty(), "rien avant la connexion");
        store.update(cx, |s, cx| {
            (s.connected, s.link) = (true, HarnessLink::Ready);
            s.service_link = Some(inser_core::harness::service::Connection { generation: 1, cursor: 0, writer, interrupted: false, uncertain: 0 });
            cx.emit(AgentsEvent::LinkChanged(HarnessLink::Ready));
        });
        (reviews, store, mock, dir)
    }

    fn stage(dir: &Path) -> Stage {
        shelf::record(dir, "r-9").unwrap().stage
    }

    /// `Local` range par Git, sur le runtime de Core : attendre qu'il ait fini.
    fn settle_down(dir: &Path, cx: &mut TestAppContext) {
        for _ in 0..200 {
            cx.run_until_parked();
            if stage(dir) == Stage::Interrupted {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("la relecture abandonnée n'est pas rangée");
    }

    /// Sans ouvrir la PR : la connexion du profil suffit, règle automatique ou non.
    #[gpui_kit::test]
    fn une_relecture_abandonnee_se_range_a_la_connexion(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let (reviews, _, mock, dir) = left_behind(root.path(), true, cx);
        settle_down(&dir, cx);
        assert_eq!((mock.calls_to("harness_stop").len(), mock.calls_to("harness_close").len()), (1, 1));
        cx.executor().advance_clock(TICK * 2);
        cx.run_until_parked();
        assert_eq!(mock.calls_to("harness_stop").len(), 1, "une seule fois");
        assert!(!dir.join("r-9.guard").exists(), "le verrou part avec le ménage");
        assert_eq!(reviews.update(cx, |r, _| r.latest("kernel", &working().pr)).unwrap().stage, Stage::Interrupted);
    }

    /// Un second Inser sur le même profil ne coupe pas la relecture du premier, mais la range s'il meurt.
    #[gpui_kit::test]
    fn une_relecture_vivante_ailleurs_n_est_pas_touchee(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        // `flock` compte par fichier ouvert : ce verrou vaut celui d'un autre processus.
        let live = shelf::hold(&root.path().join("kernel"), "r-9").unwrap();
        let (reviews, _, mock, dir) = left_behind(root.path(), true, cx);
        cx.executor().advance_clock(TICK * 2);
        cx.run_until_parked();
        assert!(mock.calls_to("harness_stop").is_empty() && mock.calls_to("harness_close").is_empty());
        assert_eq!(stage(&dir), Stage::Reviewing);
        reviews.update(cx, |r, _| {
            let shown = r.latest("kernel", &working().pr).unwrap();
            assert!(shown.stage == Stage::Reviewing && r.elsewhere(&shown));
        });
        // Le premier avance : le second le montre, sans plus.
        shelf::save(&dir, &Review { stage: Stage::Checking, ..working() }).unwrap();
        cx.executor().advance_clock(TICK);
        cx.run_until_parked();
        assert_eq!(reviews.update(cx, |r, _| r.latest("kernel", &working().pr)).unwrap().stage, Stage::Checking);
        drop(live);
        cx.executor().advance_clock(TICK);
        settle_down(&dir, cx);
        assert_eq!(mock.calls_to("harness_stop").len(), 1);
    }

    /// En consultation seule, rien n'est arrêté ni lancé, même sans propriétaire vivant.
    #[gpui_kit::test]
    fn un_inser_en_consultation_ne_range_rien(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let (reviews, store, mock, dir) = left_behind(root.path(), false, cx);
        cx.executor().advance_clock(TICK * 2);
        cx.run_until_parked();
        assert!(mock.calls_to("harness_stop").is_empty() && cx.update(|cx| AgentReviews::offer(cx)).refusal.is_some());
        assert_eq!(stage(&dir), Stage::Reviewing);
        assert_eq!(reviews.update(cx, |r, _| r.latest("kernel", &working().pr)).unwrap().stage, Stage::Interrupted);
        // Il prend la main : le ménage est pour lui.
        store.update(cx, |s, cx| {
            s.service_link.as_mut().unwrap().writer = true;
            cx.emit(AgentsEvent::LinkChanged(HarnessLink::Ready));
        });
        settle_down(&dir, cx);
        assert_eq!(mock.calls_to("harness_stop").len(), 1);
    }

    /// Du départ à la fin, un autre Inser voit cette relecture tenue ; ensuite, plus rien ne reste du verrou.
    #[gpui_kit::test]
    fn une_relecture_tient_son_verrou_jusqu_a_sa_fin(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let (reviews, store, _, dir) = left_behind(root.path(), true, cx);
        settle_down(&dir, cx);
        let reader = |engine: &str| Reader { engine: engine.into(), name: engine.into(), model: None };
        let id = reviews.update(cx, |r, cx| {
            store.update(cx, |s, _| {
                (s.session_protocols.offline_session_protocol, s.rooted_starts) = (Some(1), true);
                s.engines = serde_json::from_value(json!([{ "id": "codex", "name": "Codex", "logo": "", "provider": "openai", "providerName": "OpenAI", "accounts": true, "isolation": "native" }])).unwrap();
            });
            // Un dépôt absent : la conduite échoue dès la préparation.
            r.begin("desk-m", "/absent", &pull(8, "a"), reader("codex"), reader("codex"), cx).unwrap()
        });
        assert!(shelf::hold(&dir, &id).is_err() && shelf::record(&dir, &id).unwrap().stage == Stage::Preparing);
        for _ in 0..200 {
            cx.run_until_parked();
            if shelf::record(&dir, &id).unwrap().stage == Stage::Failed {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(shelf::record(&dir, &id).unwrap().stage, Stage::Failed);
        assert!(!dir.join(format!("{id}.guard")).exists() && shelf::hold(&dir, &id).is_ok());
    }

    /// AC-101.7 : un double clic sur « Lancer » rend la relecture déjà partie, sans en ouvrir une seconde.
    #[gpui_kit::test]
    fn dev_ins_308_un_double_clic_ne_lance_qu_une_relecture(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let (reviews, store, _, dir) = left_behind(root.path(), true, cx);
        settle_down(&dir, cx);
        let reader = || Reader { engine: "codex".into(), name: "Codex".into(), model: None };
        reviews.update(cx, |r, cx| {
            store.update(cx, |s, _| {
                (s.session_protocols.offline_session_protocol, s.rooted_starts) = (Some(1), true);
                s.engines = serde_json::from_value(json!([{ "id": "codex", "name": "Codex", "logo": "", "provider": "openai", "providerName": "OpenAI", "accounts": true, "isolation": "native" }])).unwrap();
            });
            let [first, second] = [(); 2].map(|()| r.begin("desk-m", "/absent", &pull(8, "a"), reader(), reader(), cx).unwrap());
            assert_eq!(first, second);
            let kept = |r: &mut AgentReviews, n| r.shelf("kernel").reviews.iter().filter(|r| r.pr.number == n).count();
            assert_eq!((kept(r, 8), r.running.len()), (1, 1));
            // Une autre PR a la sienne.
            assert_ne!(r.begin("desk-m", "/absent", &pull(9, "a"), reader(), reader(), cx).unwrap(), first);
            assert_eq!((kept(r, 8), kept(r, 9), r.running.len()), (1, 1, 2));
        });
    }

    /// AC-101.7 : la première réponse se perd. Le second appel porte la même clé et la même session : l'hôte
    /// rend celle qu'il a déjà ouverte, car il l'a ouverte avant que la réponse se perde. Un refus, lui, n'ouvre rien et
    /// ne se redemande pas.
    #[gpui_kit::test]
    async fn dev_ins_308_une_reponse_perdue_se_redemande_sous_la_meme_cle(cx: &mut TestAppContext) {
        for (error, asked) in [("The harness did not respond to harness_start", 2), ("Codex is signed out", 1)] {
            let (desk, _, mock) = desk(true, false, Arc::default(), cx);
            // Comme l'hôte : une session par clé, gardée même si sa réponse n'arrive pas.
            let opened = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
            let (host, lost) = (opened.clone(), std::sync::atomic::AtomicBool::new(true));
            mock.set_override("harness_start", Some(Arc::new(move |args, _| {
                let first = lost.swap(false, std::sync::atomic::Ordering::SeqCst);
                let mut host = host.lock().unwrap();
                if (!first || asked == 2) && !host.contains(&args["idempotencyKey"]) {
                    host.push(args["idempotencyKey"].clone());
                }
                let answer = if first { Err(error.into()) } else { Ok(json!({ "taskId": TASK, "offline": true })) };
                Box::pin(async move { answer })
            })));
            assert_eq!(desk.start(departure()).await.is_ok(), asked == 2);
            let calls = mock.calls_to("harness_start");
            assert_eq!(calls.len(), asked, "{error}");
            assert_eq!(opened.lock().unwrap().len(), asked / 2, "{error} : une session au plus");
            assert!(calls.iter().all(|c| c["idempotencyKey"] == "review:r:review" && c["taskId"] == TASK && *c == calls[0]), "{calls:?}");
        }
    }

    /// Le disque refuse : l'étape n'est pas tenue pour gardée, et la fiche montrée dit pourquoi.
    #[gpui_kit::test]
    fn une_etape_non_gardee_se_dit(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("kernel");
        shelf::save(&dir, &working()).unwrap();
        let reviews = cx.update(|cx| AgentReviews::install(cx, Some(root.path().into())));
        reviews.update(cx, |r, cx| {
            r.shelf("kernel");
            std::fs::remove_dir_all(&dir).unwrap();
            std::fs::write(&dir, "").unwrap();
            let why = r.keep("kernel", &dir, &working(), cx).unwrap_err();
            assert_eq!(r.latest("kernel", &working().pr).unwrap().error, Some(why));
        });
    }

    /// A coupé puis rallumé pendant que B reste allumé : le commit arrivé entre-temps n'est pas nouveau.
    #[gpui_kit::test]
    fn couper_un_projet_oublie_ses_commits_et_eux_seuls(cx: &mut TestAppContext) {
        let (_, store, _) = desk(true, false, Arc::default(), cx);
        let root = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            store.update(cx, |s, _| {
                s.connected = true;
                for (id, repo) in [("desk-1-aaaaaa", "/dev/a"), ("desk-2-bbbbbb", "/dev/b")] {
                    s.tasks.insert(id.into(), serde_json::from_value(json!({ "taskId": id, "repo": repo, "engine": "claude", "state": "closed" })).unwrap());
                }
            });
            // Un fichier d'avant : les têtes y sont communes.
            let seen = json!({ "head": "a".repeat(40), "atMs": 1, "done": true });
            let old = json!({
                "projects": { folder_key("/dev/a"): { "folder": "/dev/a" }, folder_key("/dev/b"): { "folder": "/dev/b" } },
                "heads": { pull(1, "a").pr.key(): seen, pull(2, "a").pr.key(): seen },
            });
            let dir = root.path().join("kernel");
            shelf::write(&dir, "auto.json", &old).unwrap();
            let reviews = AgentReviews::install(cx, Some(root.path().into()));
            reviews.update(cx, |r, cx| {
                let hold = |r: &mut AgentReviews, folder: &str| r.rules("kernel").into_iter().find(|(rule, _)| rule.folder == folder).unwrap().1[0].1;
                r.set_rule("kernel", "/dev/a", None, false, cx).unwrap();
                r.set_rule("kernel", "/dev/a", None, true, cx).unwrap();
                r.consider("desk-1-aaaaaa", &pull(1, "b").pr, Ok(pull(1, "b")), cx);
                assert_eq!(hold(r, "/dev/a"), Hold::Known, "déjà là au rallumage");
                r.consider("desk-2-bbbbbb", &pull(2, "b").pr, Ok(pull(2, "b")), cx);
                assert_eq!(hold(r, "/dev/b"), Hold::Settling, "B n'a pas été coupé");
            });
            assert!(serde_json::from_slice::<serde_json::Value>(&std::fs::read(dir.join("auto.json")).unwrap()).unwrap().get("heads").is_none());
        });
    }

    /// Recette du 31/12/2026 : poussé trois secondes après l'allumage, un commit n'était jamais relu.
    #[gpui_kit::test]
    fn un_commit_pousse_juste_apres_l_allumage_est_nouveau(cx: &mut TestAppContext) {
        struct Moving(Rc<RefCell<Vec<PrSnapshot>>>);
        impl Forge for Moving {
            fn pull(&self, pr: &PrRef, _: &App) -> LocalBoxFuture<'static, Result<PrSnapshot, String>> {
                let found = self.0.borrow().iter().find(|p| p.pr.same(pr)).cloned().ok_or_else(String::new);
                async { found }.boxed_local()
            }
            fn size(&self, _: &PrSnapshot, _: &App) -> LocalBoxFuture<'static, Option<PrSize>> {
                async { None }.boxed_local()
            }
        }
        let (_, store, _) = desk(true, false, Arc::default(), cx);
        let root = tempfile::tempdir().unwrap();
        let now = Rc::new(RefCell::new(vec![pull(1, "a"), pull(2, "a")]));
        let reviews = cx.update(|cx| {
            store.update(cx, |s, cx| {
                s.connected = true;
                for n in [1, 2] {
                    let id = format!("desk-179600000000{n}-aaaaaa");
                    s.tasks.insert(id.clone(), serde_json::from_value(json!({ "taskId": id, "repo": "/dev/a", "engine": "claude", "state": "closed" })).unwrap());
                    s.choose_pr(&id, &pull(n, "a"), inser_core::session_panel::pr_link::LinkOrigin::Manual, cx).unwrap();
                }
            });
            let reviews = AgentReviews::install(cx, Some(root.path().into()));
            reviews.update(cx, |r, cx| {
                r.set_forge(Rc::new(Moving(now.clone())));
                r.watch(cx);
            });
            reviews
        });
        // La boucle a fait son premier tour, sans règle : le suivant est dans une minute.
        cx.run_until_parked();
        let holds = |cx: &mut TestAppContext| reviews.update(cx, |r, _| r.rules("kernel")[0].1.iter().cloned().collect::<BTreeMap<_, _>>());
        reviews.update(cx, |r, cx| r.set_rule_from("kernel", "/dev/a", None, true, Some(&pull(1, "a")), cx).unwrap());
        // La PR montrée reçoit un commit avant même la première lecture.
        now.borrow_mut()[0] = pull(1, "b");
        cx.run_until_parked();
        assert_eq!(holds(cx), BTreeMap::from([("o/p#1".into(), Hold::Settling), ("o/p#2".into(), Hold::Known)]), "lues sans attendre la minute");
        // L'autre, déjà lue, en reçoit un dans la première minute.
        now.borrow_mut()[1] = pull(2, "b");
        cx.executor().advance_clock(TICK);
        cx.run_until_parked();
        assert_eq!(holds(cx)["o/p#2"], Hold::Settling);
    }

    /// L'autre PR du projet, déjà lue, reçoit un commit alors que sa première lecture échoue : il reste nouveau. Lue il y
    /// a longtemps, elle a pu le recevoir avant la règle : il ne coûte rien.
    #[gpui_kit::test]
    fn un_commit_pousse_pendant_une_lecture_manquee_est_nouveau(cx: &mut TestAppContext) {
        for (ago, expected) in [(60_000, Hold::Settling), (super::super::auto::STEADY_MS, Hold::Known)] {
            let (_, store, _) = desk(true, false, Arc::default(), cx);
            let root = tempfile::tempdir().unwrap();
            cx.update(|cx| {
                store.update(cx, |s, cx| {
                    s.connected = true;
                    // Deux sessions par PR, la lecture la plus ancienne en premier.
                    let at = now_ms() - ago;
                    for (n, pr, head, date) in [(1, 1, "b", at - 1), (2, 2, "c", at - 1), (3, 2, "a", at), (4, 1, "c", at)] {
                        let id = format!("desk-179600000000{n}-aaaaaa");
                        s.tasks.insert(id.clone(), serde_json::from_value(json!({ "taskId": id, "repo": "/dev/a", "engine": "claude", "state": "closed" })).unwrap());
                        let read = PrSnapshot { observed_at_ms: date, ..pull(pr, head) };
                        s.choose_pr(&id, &read, inser_core::session_panel::pr_link::LinkOrigin::Manual, cx).unwrap();
                    }
                });
                let reviews = AgentReviews::install(cx, Some(root.path().into()));
                reviews.update(cx, |r, cx| {
                    r.set_rule_from("kernel", "/dev/a", None, true, Some(&pull(1, "a")), cx).unwrap();
                    let heads = r.rule("kernel", "/dev/a").unwrap().heads;
                    assert_eq!(heads[&pull(1, "a").pr.key()].head, pull(1, "a").head_sha, "la PR montrée prime");
                    if ago < super::super::auto::STEADY_MS {
                        assert_eq!(heads[&pull(2, "a").pr.key()].head, pull(2, "a").head_sha, "dernière lecture");
                    }
                    r.consider("desk-1796000000002-aaaaaa", &pull(2, "a").pr, Err(String::new()), cx);
                    r.consider("desk-1796000000002-aaaaaa", &pull(2, "b").pr, Ok(pull(2, "b")), cx);
                    assert_eq!(r.rules("kernel")[0].1, [("o/p#2".to_string(), expected)], "lue il y a {ago} ms");
                });
            });
        }
    }

    /// Écartée sous une plage, rétablie sous une autre : ce qui l'écartait se lève, et le disque suit.
    #[gpui_kit::test]
    fn retablir_une_remarque_leve_ce_qui_l_ecartait(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("kernel");
        let mut review = working();
        review.stage = Stage::Ready;
        review.remarks = [("m1 p l6", 6, 6), ("m2 p l5 l6 l7", 5, 7), ("m3 p l9", 9, 9)].into_iter().map(|(trace, start, end)| serde_json::from_value(json!({
            "finding": { "path": "a.py", "side": "after", "start": start, "end": end, "title": "t", "scenario": "s", "severity": "important", "category": "bug" },
            "standing": "kept", "lines": ["x"], "publishable": true, "mark": trace.split(' ').next().unwrap(), "trace": trace, "opinion": null, "choice": null,
            "hiddenBy": if start == 5 { json!(["m0 p l6"]) } else { json!([]) },
        })).unwrap()).collect();
        shelf::save(&dir, &review).unwrap();
        let reviews = cx.update(|cx| AgentReviews::install(cx, Some(root.path().into())));
        reviews.update(cx, |r, cx| {
            let on_disk = || shelf::open(&dir, now_ms()).1.into_values().flatten().collect::<Vec<_>>();
            // Une ancienne relecture a écarté la ligne 6 seule ; celle-ci la rend bornée 5-7.
            r.shelf("kernel").dismissed.insert(working().pr.key(), BTreeSet::from(["m0 p l6".to_string()]));
            r.choose("kernel", "r-9", 2, Some(Choice::Dismissed), cx).unwrap();
            assert_eq!(on_disk(), ["m0 p l6", "m3 p l9 ~-3:-3 ~-4:-2"]);
            r.choose("kernel", "r-9", 1, None, cx).unwrap();
            assert_eq!(on_disk(), ["m3 p l9 ~-3:-3 ~-4:-2"]);
            // Écartée à côté d'une autre, elle garde ce qui a été laissé.
            r.choose("kernel", "r-9", 0, Some(Choice::Dismissed), cx).unwrap();
            assert_eq!(on_disk(), ["m1 p l6 ~-1:1", "m3 p l9 ~-3:-3 ~-4:-2"]);
            // Ajouter à la correction une remarque montrée ne lève pas une autre, écartée, qui finit par la même ligne.
            r.shelf("kernel").dismissed.insert(working().pr.key(), BTreeSet::from(["m5 p l4 l9".to_string()]));
            r.choose("kernel", "r-9", 2, Some(Choice::Corrected), cx).unwrap();
            assert_eq!(r.shelf("kernel").dismissed[&working().pr.key()], BTreeSet::from(["m5 p l4 l9".to_string()]));
            // Une fiche d'avant ne garde que l'empreinte : la rétablir la lève encore.
            r.shelf("kernel").dismissed.insert(working().pr.key(), BTreeSet::from(["m2".to_string(), "m9".to_string()]));
            r.choose("kernel", "r-9", 1, None, cx).unwrap();
            assert_eq!(on_disk(), ["m9"]);
        });
    }

    /// Le modèle montré est celui qui part : celui des réglages pour son moteur, sinon le premier montré.
    #[gpui_kit::test]
    async fn le_modele_montre_est_celui_qui_part(cx: &mut TestAppContext) {
        let (desk, store, mock) = desk(true, false, Arc::default(), cx);
        desk.start(departure()).await.unwrap();
        assert_eq!(mock.calls_to("harness_start")[0]["model"], "gpt-6.1-sol");
        store.update(cx, |s, _| {
            s.engines = serde_json::from_value(json!([
                { "id": "claude", "name": "Claude Code", "logo": "", "provider": "claude", "providerName": "Anthropic", "accounts": true, "isolation": "native" },
                { "id": "codex", "name": "Codex", "logo": "", "provider": "openai", "providerName": "OpenAI", "accounts": true, "isolation": "native" },
            ])).unwrap();
            s.models.insert("claude".into(), serde_json::from_value(json!([{ "id": "opus", "name": "Opus 5.6" }, { "id": "haiku", "name": "Haiku 5.5" }])).unwrap());
        });
        let names = |cx: &mut TestAppContext| cx.update(|cx| AgentReviews::offer(cx)).readers.into_iter().map(|r| r.model.map(|m| m.name)).collect::<Vec<_>>();
        assert_eq!(names(cx), [Some("Opus 5.6".into()), None], "le catalogue de Codex n'est pas lu");
        cx.update(|cx| TaskDefaultsStore::global(cx).update(cx, |d, _| (d.defaults.engine, d.defaults.model) = (Some("claude-bash".into()), Some("haiku".into()))));
        assert_eq!(names(cx)[0].as_deref(), Some("Haiku 5.5"));
    }

    #[gpui_kit::test]
    async fn sans_confirmation_hors_ligne_la_session_est_arretee_et_fermee(cx: &mut TestAppContext) {
        let (desk, _, mock) = desk(false, false, Arc::default(), cx);
        assert!(desk.start(departure()).await.is_err());
        assert_eq!((mock.calls_to("harness_stop").len(), mock.calls_to("harness_close").len()), (1, 1));
    }
}
