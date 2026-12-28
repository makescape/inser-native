//! Réglages lus et écrits par le store : programme et comptes des moteurs, fournisseurs, MCP,
//! places, budget, confiance, drapeaux, modules, objectifs, usage (port de `store.ts`).

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use futures::future::Shared;
use gpui_kit::{AsyncApp, Context, Task, WeakEntity};

use super::*;
use crate::derive::{KnownRepo, project_repos};
use crate::settings::budgets::{budget_read_only, budget_uncertain, budget_unavailable};
use crate::settings::pages::resolve_settings_page;
use crate::usage::{USAGE_TIMING, UsageTarget, account_target, meters_of, usage_key};
use crate::thread::goal_words::goal_call_error;
use crate::usage_summary::period_range;

/// Les modules expérimentaux gardés dans un `ModuleSlot`.
#[derive(Clone, Copy)]
enum ModuleKey {
    Fallbacks,
    Secrets,
    Schedules,
}

/// La réponse d'une lecture de compte ; `None` : la connexion a changé entre-temps.
type AccountAnswer = Option<Result<AccountView, String>>;

/// Une lecture de compte (`harness_account`) en vol, partagée par les compteurs et les réglages
/// des moteurs. `ticket` la distingue d'une lecture plus récente du même compte, ou d'une
/// connexion précédente.
#[derive(Clone)]
pub(super) struct AccountRead {
    pub(super) ticket: u64,
    /// Une relecture a été demandée pendant celle-ci : elle part après.
    again: Rc<Cell<bool>>,
    task: Shared<Task<AccountAnswer>>,
}

/// Les enregistrements d'un moteur sur une connexion ([`AgentsStore::begin_engine_save`]).
#[derive(Default)]
pub(super) struct EngineSaves {
    generation: u64,
    /// Numéro du dernier enregistrement envoyé.
    requested: u64,
    /// Numéro du dernier enregistrement dont la réponse a été appliquée : une réponse plus
    /// ancienne, arrivée après lui, est écartée.
    applied: u64,
    /// L'état activé confirmé par le dernier appliqué, gardé contre les lectures des moteurs
    /// parties avant lui ; `None` une fois qu'une lecture partie après a répondu.
    confirmed: Option<Confirmed>,
}

/// L'état activé confirmé par un enregistrement appliqué.
struct Confirmed {
    enabled: bool,
    /// Numéro de la première lecture des moteurs partie après l'application.
    since: u64,
    /// Une lecture partie avant a dit le contraire : la valeur confirmée a été gardée.
    contradicted: bool,
}

/// Le prochain pas d'une lecture de compte des réglages.
enum AccountStep {
    /// Une lecture qui convient : sa réponse est la nôtre.
    Join(Shared<Task<AccountAnswer>>),
    /// Une lecture partie avant la demande : la laisser finir, puis relire.
    Wait(Shared<Task<AccountAnswer>>),
    /// Rien à lire (lecture fraîche, ou connexion changée).
    Done(Box<AccountAnswer>),
}

/// Le refus de `harness_engine_maintenance` pour un moteur sans programme à lire (Grok, joint
/// directement par le harness). Le registre ne le dit pas : seul ce refus le distingue d'une panne.
fn says_no_program(error: &str) -> bool {
    error.contains("has no program ") || error.contains("n’a pas de programme ")
}

impl AgentsStore {
    fn patch_setup(&mut self, engine: &str, cx: &mut Context<Self>, patch: impl FnOnce(&mut EngineSetup)) {
        patch(self.setup.entry(engine.to_string()).or_default());
        self.changed(cx);
    }

    fn descriptor_of(&self, engine: &str) -> Option<EngineDescriptor> {
        self.settings_engines().iter().find(|e| e.id == engine).cloned()
    }

    /// Attend `ms` (1 ms au moins : une boucle de relecture rend toujours la main).
    async fn pause(cx: &mut AsyncApp, ms: u64) {
        cx.background_executor().timer(Duration::from_millis(ms.max(1))).await;
    }

    /// `harness_account` d'un compte ; son erreur reste à côté de lui. Le compte d'un moteur à
    /// comptes se lit comme son compteur (même lecture, une à la fois par fournisseur) ; `reuse` :
    /// une lecture en vol ou de moins d'une minute suffit, sinon (relecture voulue, après une
    /// action) la réponse vient d'une lecture partie après la demande.
    async fn load_view(
        this: &WeakEntity<Self>,
        engine: &EngineDescriptor,
        id: &str,
        generation: u64,
        reuse: bool,
        cx: &mut AsyncApp,
    ) {
        let result = if engine.accounts {
            let Some(result) = Self::read_account(this, account_target(engine, Some(id)), generation, reuse, cx).await else {
                return;
            };
            result
        } else {
            let call = if id == ONLY_ACCOUNT {
                AccountCall { provider: engine.provider.clone(), ..Default::default() }
            } else {
                AccountCall { provider: engine.provider.clone(), account: Some(id.to_string()), ..Default::default() }
            };
            let Ok(read) = this.update(cx, |_, cx| Self::client(cx).account(call)) else { return };
            read.await
        };
        let _ = this.update(cx, |s, cx| {
            if generation != s.rt.generation {
                return;
            }
            match result {
                Ok(view) => {
                    s.patch_setup(&engine.id, cx, |st| {
                        st.views.insert(id.to_string(), view);
                        st.view_errors.remove(id);
                    });
                }
                Err(e) => s.patch_setup(&engine.id, cx, |st| {
                    st.view_errors.insert(id.to_string(), e);
                    st.views.remove(id);
                }),
            }
        });
    }

    /// Le compte `target` pour les réglages, par la lecture partagée avec son compteur. `reuse` :
    /// une lecture en vol, ou une réponse de moins d'une minute, suffit. Sinon, une lecture partie
    /// avant la demande finit d'abord, et seule une lecture partie après elle répond.
    async fn read_account(
        this: &WeakEntity<Self>,
        target: UsageTarget,
        generation: u64,
        reuse: bool,
        cx: &mut AsyncApp,
    ) -> AccountAnswer {
        let key = usage_key(&target);
        let since = if reuse { None } else { Some(this.update(cx, |s, _| s.rt.next_account_read).ok()?) };
        loop {
            let step = this
                .update(cx, |s, cx| {
                    if generation != s.rt.generation {
                        return AccountStep::Done(Box::new(None));
                    }
                    if let Some(running) = s.rt.usage_reads.get(&key) {
                        return if since.is_none_or(|t| running.ticket >= t) {
                            AccountStep::Join(running.task.clone())
                        } else {
                            AccountStep::Wait(running.task.clone())
                        };
                    }
                    if reuse
                        && let Some(slot) = s.usage.get(&key)
                        && slot.at.is_some_and(|at| crate::now_ms() - at < USAGE_TIMING.fresh)
                    {
                        match (&slot.error, &slot.view) {
                            (Some(e), _) => return AccountStep::Done(Box::new(Some(Err(e.clone())))),
                            (None, Some(view)) => return AccountStep::Done(Box::new(Some(Ok(view.clone())))),
                            (None, None) => {}
                        }
                    }
                    AccountStep::Join(s.start_account_read(target.clone(), cx).task)
                })
                .ok()?;
            match step {
                AccountStep::Join(task) => return task.await,
                // Sa fin retire son inscription (ou inscrit la relecture demandée) avant de répondre.
                AccountStep::Wait(task) => {
                    task.await;
                }
                AccountStep::Done(answer) => return *answer,
            }
        }
    }

    // La lecture automatique de la nouvelle session existe aussi sur les anciens
    // liens sans inventaire. Les gestes de maintenance exigent une annonce explicite.
    fn program_readable(&self) -> bool {
        matches!(self.link, HarnessLink::Ready) && self.harness_offers("harness_engine_maintenance")
    }

    fn maintenance_allowed(&self, method: &str) -> bool {
        self.harness_announces("harness_engine_maintenance") && self.harness_announces(method)
    }

    async fn load_program(
        this: &WeakEntity<Self>,
        engine: &str,
        generation: u64,
        refresh: Option<MaintenanceRefresh>,
        cx: &mut AsyncApp,
    ) -> Option<EngineMaintenance> {
        let call = MaintenanceCall { engine: engine.to_string(), refresh };
        let read = this.update(cx, |s, cx| {
            (generation == s.rt.generation && s.program_readable()
                && (call.refresh.is_none() || s.harness_announces("harness_engine_maintenance")))
                .then(|| Self::client(cx).engine_maintenance(call))
        }).ok()??;
        let result = read.await;
        this.update(cx, |s, cx| {
            if generation != s.rt.generation {
                return None;
            }
            match result {
                Ok(program) => {
                    let updating = program.update.as_ref().is_some_and(|u| u.updating);
                    s.patch_setup(engine, cx, |st| {
                        st.program = Some(program.clone());
                        st.program_error = None;
                        st.no_program = false;
                    });
                    if updating {
                        s.follow_update(engine.to_string(), generation, cx).detach();
                    }
                    Some(program)
                }
                Err(e) => {
                    let none = says_no_program(&e);
                    s.patch_setup(engine, cx, |st| {
                        st.no_program = none;
                        st.program_error = (!none).then_some(e);
                    });
                    None
                }
            }
        })
        .ok()
        .flatten()
    }

    /// La liste des comptes, puis l'état de chacun, un à la fois comme le harness les lit.
    /// `reuse` : l'état d'un compte déjà en lecture, ou lu il y a moins d'une minute, suffit.
    async fn load_accounts(
        this: &WeakEntity<Self>,
        engine: &EngineDescriptor,
        generation: u64,
        program: Option<EngineMaintenance>,
        reuse: bool,
        cx: &mut AsyncApp,
    ) {
        if !engine.accounts {
            // Un seul compte : il ne se lit qu'avec un programme.
            if program.is_some_and(|p| p.source != ProgramSource::Missing) {
                Self::load_view(this, engine, ONLY_ACCOUNT, generation, reuse, cx).await;
            } else {
                let _ = this.update(cx, |s, cx| {
                    s.patch_setup(&engine.id, cx, |st| {
                        st.views.clear();
                        st.view_errors.clear();
                    })
                });
            }
            return;
        }
        let Ok(read) = this.update(cx, |_, cx| Self::client(cx).engine_accounts(EngineCall { engine: engine.id.clone() })) else {
            return;
        };
        let accounts = match read.await {
            Ok(accounts) => accounts,
            Err(e) => {
                let _ = this.update(cx, |s, cx| {
                    if generation == s.rt.generation {
                        s.patch_setup(&engine.id, cx, |st| st.accounts_error = Some(e));
                    }
                });
                return;
            }
        };
        let kept = this.update(cx, |s, cx| {
            if generation != s.rt.generation {
                return false;
            }
            s.meter_accounts.insert(engine.id.clone(), accounts.clone());
            s.patch_setup(&engine.id, cx, |st| {
                st.accounts = Some(accounts.clone());
                st.accounts_error = None;
                st.views.retain(|id, _| accounts.iter().any(|a| a.account.id == *id));
                st.view_errors.retain(|id, _| accounts.iter().any(|a| a.account.id == *id));
            });
            true
        });
        if !matches!(kept, Ok(true)) {
            return;
        }
        for a in &accounts {
            Self::load_view(this, engine, &a.account.id, generation, reuse, cx).await;
        }
    }

    /// Relit le programme tant qu'une mise à jour tourne (`update.updating`), jusqu'à son `last`.
    fn follow_update(&mut self, engine: String, generation: u64, cx: &mut Context<Self>) -> Task<()> {
        if !self.rt.following_updates.insert(engine.clone()) {
            return Task::ready(());
        }
        cx.spawn(async move |this, cx| {
            loop {
                let Ok((go, poll)) = this.update(cx, |s, _| {
                    let updating = s
                        .setup
                        .get(&engine)
                        .and_then(|st| st.program.as_ref())
                        .and_then(|p| p.update.as_ref())
                        .is_some_and(|u| u.updating);
                    (generation == s.rt.generation && updating, s.setup_poll_ms)
                }) else {
                    return;
                };
                if !go {
                    break;
                }
                Self::pause(cx, poll).await;
                let Ok(read) = this.update(cx, |s, cx| {
                    (generation == s.rt.generation && s.program_readable())
                        .then(|| Self::client(cx).engine_maintenance(MaintenanceCall { engine: engine.clone(), refresh: None }))
                }) else {
                    return;
                };
                let Some(read) = read else { break };
                let result = read.await;
                let stop = this
                    .update(cx, |s, cx| {
                        if generation != s.rt.generation {
                            return true;
                        }
                        match result {
                            Ok(program) => {
                                s.patch_setup(&engine, cx, |st| {
                                    st.program = Some(program);
                                    st.program_error = None;
                                });
                                false
                            }
                            Err(e) => {
                                s.patch_setup(&engine, cx, |st| st.error = Some(e));
                                true
                            }
                        }
                    })
                    .unwrap_or(true);
                if stop {
                    break;
                }
            }
            let _ = this.update(cx, |s, _| s.rt.following_updates.remove(&engine));
        })
    }

    /// Une action sur un moteur : son opération pendant l'appel, son refus affiché tel quel ensuite.
    fn act<F>(&mut self, engine: &str, op: EngineOp, cx: &mut Context<Self>, run: F) -> Task<bool>
    where
        F: AsyncFnOnce(WeakEntity<Self>, u64, &mut AsyncApp) -> Result<(), String> + 'static,
    {
        if self.setup.get(engine).is_some_and(|s| s.op.is_some()) {
            return Task::ready(false);
        }
        let generation = self.rt.generation;
        let held = op.clone();
        self.patch_setup(engine, cx, |st| {
            st.op = Some(op);
            st.error = None;
        });
        let engine = engine.to_string();
        cx.spawn(async move |this, cx| {
            let result = run(this.clone(), generation, cx).await;
            this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return result.is_ok();
                }
                s.patch_setup(&engine, cx, |st| {
                    if let Err(e) = &result {
                        st.error = Some(e.clone());
                    }
                    if st.op.as_ref() == Some(&held) {
                        st.op = None;
                    }
                });
                result.is_ok()
            })
            .unwrap_or(false)
        })
    }

    /// Numérote un enregistrement de la configuration de `engine` à son envoi, sur la connexion en
    /// cours ; sa réponse se donne ensuite à [`Self::engine_save_applied`].
    pub fn begin_engine_save(&mut self, engine: &str) -> EngineSave {
        let generation = self.rt.generation;
        let saves = self.rt.engine_saves.entry(engine.to_string()).or_default();
        if saves.generation != generation {
            *saves = EngineSaves { generation, ..Default::default() };
        }
        saves.requested += 1;
        EngineSave { engine: engine.to_string(), generation, revision: saves.requested }
    }

    /// Un enregistrement numéroté et sa réponse d'un coup (aucun autre en vol).
    pub fn engine_enabled_saved(&mut self, engine: &str, enabled: bool, cx: &mut Context<Self>) -> Task<()> {
        let save = self.begin_engine_save(engine);
        self.engine_save_applied(save, enabled, cx)
    }

    /// Un réglage enregistré dans le harness (Réglages › Agents › OpenCode) a activé ou désactivé
    /// `engine` : la réponse de l'enregistrement le dit tout de suite au descripteur gardé, que la
    /// nouvelle session lit pour son envoi, son avis et la lecture des réglages du moteur, sans
    /// attendre une reconnexion. Une réponse d'une connexion abandonnée, ou d'un enregistrement
    /// envoyé avant un autre déjà appliqué, est écartée sans rien changer. Les moteurs se relisent
    /// ensuite ; une lecture déjà en vol, partie avant l'enregistrement, ne publie pas l'ancien
    /// état (la valeur confirmée reste, voir [`Self::keep_confirmed_engines`]) et elle est refaite
    /// une fois si elle le disait. Un harness qui n'annonce pas `enabled` n'en reçoit pas. Une
    /// relecture refusée laisse la réponse de l'enregistrement, la dernière preuve : seul le
    /// dernier appliqué de la connexion en cours se rétablit. Le programme et les comptes du
    /// moteur, déjà lus ou en lecture, se relisent aussi.
    pub fn engine_save_applied(&mut self, save: EngineSave, enabled: bool, cx: &mut Context<Self>) -> Task<()> {
        let EngineSave { engine, generation, revision } = save;
        let current = self.rt.generation;
        let since = self.rt.next_engines_read;
        let Some(saves) = self.rt.engine_saves.get_mut(&engine).filter(|s| generation == current && s.generation == generation)
        else {
            return Task::ready(());
        };
        if revision <= saves.applied {
            return Task::ready(());
        }
        saves.applied = revision;
        saves.confirmed = Some(Confirmed { enabled, since, contradicted: false });
        self.apply_engine_enabled(&engine, enabled, cx);
        self.setup_saved(&engine, cx);
        let first = self.reload_engines(cx);
        cx.spawn(async move |this, cx| {
            first.await;
            // La lecture rejointe, partie avant l'enregistrement, disait l'ancien état (gardé
            // confirmé), ou la lecture neuve le dit encore : une seconde part après.
            let Ok(Some(again)) = this.update(cx, |s, cx| {
                (s.last_engine_save(&engine, revision, generation)
                    && (s.engine_enabled_stale(&engine, enabled) || s.engine_save_contradicted(&engine)))
                .then(|| s.reload_engines(cx))
            }) else {
                return;
            };
            again.await;
            let _ = this.update(cx, |s, cx| {
                if s.last_engine_save(&engine, revision, generation)
                    && s.engine_enabled_stale(&engine, enabled)
                    && matches!(s.engines_read, EnginesRead::Failed(_))
                {
                    s.apply_engine_enabled(&engine, enabled, cx);
                }
            });
        })
    }

    /// `revision` est le dernier enregistrement appliqué de `engine`, sur la connexion `generation`
    /// encore en place.
    fn last_engine_save(&self, engine: &str, revision: u64, generation: u64) -> bool {
        self.rt.generation == generation
            && self.rt.engine_saves.get(engine).is_some_and(|s| s.generation == generation && s.applied == revision)
    }

    /// Une lecture partie avant le dernier enregistrement appliqué de `engine` a dit le contraire.
    fn engine_save_contradicted(&self, engine: &str) -> bool {
        self.rt.engine_saves.get(engine).and_then(|s| s.confirmed.as_ref()).is_some_and(|c| c.contradicted)
    }

    /// La lecture des moteurs numéro `ticket` de la connexion en cours peut publier sa liste
    /// (`harness_engines`) : aucune lecture partie après elle (relecture ou lecture d'un drapeau)
    /// n'a déjà publié la sienne. Acceptée, elle devient la dernière publiée de la connexion.
    pub(super) fn accept_engines_read(&mut self, ticket: u64) -> bool {
        if self.engines_read_superseded(ticket) {
            return false;
        }
        self.rt.engines_applied = Some((self.rt.generation, ticket));
        true
    }

    /// Une lecture partie après la lecture numéro `ticket`, sur la connexion en cours, a déjà
    /// publié sa liste : la réponse de celle-ci, réussie ou refusée, ne décrit plus le registre.
    pub(super) fn engines_read_superseded(&self, ticket: u64) -> bool {
        self.rt.engines_applied.is_some_and(|(g, t)| g == self.rt.generation && t > ticket)
    }

    /// Appelé par la lecture des moteurs numéro `ticket` de la connexion en cours, la liste reçue
    /// déjà en place et avant d'en notifier les observateurs. Partie avant un enregistrement
    /// appliqué, elle ne publie pas l'ancien état activé du moteur : la valeur confirmée reste, et
    /// la relecture est demandée. Partie après, elle fait foi et la garde est levée.
    pub(super) fn keep_confirmed_engines(&mut self, ticket: u64) {
        let generation = self.rt.generation;
        let mut kept = Vec::new();
        for (engine, saves) in self.rt.engine_saves.iter_mut().filter(|(_, s)| s.generation == generation) {
            match saves.confirmed.as_ref().map(|c| (ticket < c.since, c.enabled)) {
                Some((true, enabled)) => kept.push((engine.clone(), enabled)),
                Some((false, _)) => saves.confirmed = None,
                None => {}
            }
        }
        for (engine, enabled) in kept {
            if self.set_engine_enabled(&engine, enabled)
                && let Some(c) = self.rt.engine_saves.get_mut(&engine).and_then(|s| s.confirmed.as_mut())
            {
                c.contradicted = true;
            }
        }
    }

    /// Une configuration enregistrée change ce que le harness lit du moteur (programme, serveur) :
    /// ses réglages déjà lus se relisent ; une lecture en vol, partie avant, est refaite à sa fin.
    fn setup_saved(&mut self, engine: &str, cx: &mut Context<Self>) {
        let generation = self.rt.generation;
        if self.rt.loading_setup.get(engine) == Some(&generation) {
            self.rt.setup_again.insert(engine.to_string(), generation);
        } else if self.setup.contains_key(engine) {
            self.load_setup(engine, true, cx).detach();
        }
    }

    /// Le descripteur gardé de `engine` dit le contraire de `enabled`.
    fn engine_enabled_stale(&self, engine: &str, enabled: bool) -> bool {
        self.engines.iter().chain(&self.machine_engines).any(|e| e.id == engine && e.enabled.is_some_and(|on| on != enabled))
    }

    /// Reporte `enabled` sur les descripteurs de `engine` qui l'annoncent déjà.
    fn apply_engine_enabled(&mut self, engine: &str, enabled: bool, cx: &mut Context<Self>) {
        if self.set_engine_enabled(engine, enabled) {
            self.changed(cx);
        }
    }

    /// Reporte `enabled` sans notifier ; `false` : rien ne le contredisait.
    fn set_engine_enabled(&mut self, engine: &str, enabled: bool) -> bool {
        if !self.engine_enabled_stale(engine, enabled) {
            return false;
        }
        for e in self.engines.iter_mut().chain(self.machine_engines.iter_mut()).filter(|e| e.id == engine && e.enabled.is_some()) {
            e.enabled = Some(enabled);
        }
        true
    }

    /// Lit programme, comptes et état de chaque compte d'un moteur (une fois, sauf `force`).
    pub fn load_setup(&mut self, engine: &str, force: bool, cx: &mut Context<Self>) -> Task<()> {
        if !self.program_readable() {
            return Task::ready(());
        }
        let Some(descriptor) = self.descriptor_of(engine) else { return Task::ready(()) };
        // Un pilote d'API n'a ni programme ni comptes : son état se lit dans ses instances.
        let generation = self.rt.generation;
        // Une lecture d'une connexion abandonnée ne retient plus celle-ci.
        if descriptor.is_api() || self.rt.loading_setup.get(engine) == Some(&generation) {
            return Task::ready(());
        }
        if !force && self.setup.get(engine).is_some_and(EngineSetup::program_read) {
            return Task::ready(());
        }
        self.rt.loading_setup.insert(engine.to_string(), generation);
        self.patch_setup(engine, cx, |st| st.loading = true);
        let engine = engine.to_string();
        cx.spawn(async move |this, cx| {
            let program = Self::load_program(&this, &engine, generation, None, cx).await;
            if this.update(cx, |s, _| s.rt.generation).ok() == Some(generation) {
                // Sans `force`, un compte déjà lu par son compteur n'est pas relu (démarrage).
                Self::load_accounts(&this, &descriptor, generation, program, !force, cx).await;
            }
            let _ = this.update(cx, |s, cx| {
                // Seule la lecture inscrite se retire : pas celle de la connexion suivante.
                if s.rt.loading_setup.get(&engine) == Some(&generation) {
                    s.rt.loading_setup.remove(&engine);
                }
                if generation != s.rt.generation {
                    return;
                }
                s.patch_setup(&engine, cx, |st| st.loading = false);
                // Partie avant un enregistrement de la configuration : relue tout de suite après.
                if s.rt.setup_again.get(&engine) == Some(&generation) {
                    s.rt.setup_again.remove(&engine);
                    s.load_setup(&engine, true, cx).detach();
                }
            });
        })
    }

    /// Relit le programme sur la machine (`refresh: manual`).
    pub fn refresh_program(&mut self, engine: &str, cx: &mut Context<Self>) -> Task<bool> {
        if !self.harness_announces("harness_engine_maintenance") {
            return Task::ready(false);
        }
        let Some(descriptor) = self.descriptor_of(engine) else { return Task::ready(false) };
        let name = engine.to_string();
        self.act(engine, EngineOp::Refresh, cx, async move |this, generation, cx| {
            let program = Self::load_program(&this, &name, generation, Some(MaintenanceRefresh::Manual), cx).await;
            if !descriptor.accounts && this.update(cx, |s, _| s.rt.generation).ok() == Some(generation) {
                Self::load_accounts(&this, &descriptor, generation, program, false, cx).await;
            }
            Ok(())
        })
    }

    /// Installe la copie de termorcharness (`harness_engine_install`), puis relit le moteur.
    pub fn install_engine(&mut self, engine: &str, cx: &mut Context<Self>) -> Task<()> {
        if !self.maintenance_allowed("harness_engine_install") {
            return Task::ready(());
        }
        let Some(descriptor) = self.descriptor_of(engine) else { return Task::ready(()) };
        if self.setup.get(engine).is_some_and(|s| s.op.is_some()) {
            return Task::ready(());
        }
        self.rt.install_cancelled = false;
        let generation = self.rt.generation;
        self.patch_setup(engine, cx, |st| {
            st.op = Some(EngineOp::Install);
            st.error = None;
        });
        let install = Self::client(cx).install_engine(EngineCall { engine: engine.to_string() });
        let engine = engine.to_string();
        cx.spawn(async move |this, cx| {
            let result = install.await;
            let go = this
                .update(cx, |s, cx| {
                    if generation != s.rt.generation {
                        return false;
                    }
                    // Une annulation est le choix de l'utilisateur, pas une erreur.
                    let cancelled = s.rt.install_cancelled;
                    s.patch_setup(&engine, cx, |st| {
                        if let Err(e) = result
                            && !cancelled
                        {
                            st.error = Some(e);
                        }
                        st.op = None;
                    });
                    true
                })
                .unwrap_or(false);
            if !go {
                return;
            }
            let program = Self::load_program(&this, &engine, generation, None, cx).await;
            if this.update(cx, |s, _| s.rt.generation).ok() == Some(generation) {
                Self::load_accounts(&this, &descriptor, generation, program, false, cx).await;
            }
        })
    }

    /// Arrête l'installation en cours (une seule par machine).
    pub fn cancel_install(&mut self, cx: &mut Context<Self>) -> Task<()> {
        if !self.maintenance_allowed("harness_install_cancel") {
            return Task::ready(());
        }
        let engine = self.setup.iter().find(|(_, s)| s.op == Some(EngineOp::Install)).map(|(e, _)| e.clone());
        self.rt.install_cancelled = true;
        let call = Self::client(cx).cancel_install();
        cx.spawn(async move |this, cx| {
            if let Err(e) = call.await {
                let _ = this.update(cx, |s, cx| {
                    s.rt.install_cancelled = false;
                    if let Some(engine) = &engine {
                        s.patch_setup(engine, cx, |st| st.error = Some(e));
                    }
                });
            }
        })
    }

    /// Lance la mise à jour (`confirmed` : la note de `UpdateTarget` a été confirmée) et la suit.
    pub fn update_engine(&mut self, engine: &str, confirmed: bool, cx: &mut Context<Self>) -> Task<bool> {
        if !self.maintenance_allowed("harness_engine_update") || self.descriptor_of(engine).is_none() {
            return Task::ready(false);
        }
        let name = engine.to_string();
        self.act(engine, EngineOp::Update, cx, async move |this, generation, cx| {
            let call = UpdateCall { engine: name.clone(), confirmed };
            // La tâche peut démarrer après la déconnexion ou sur le lien suivant.
            let read = this.update(cx, |s, cx| {
                (generation == s.rt.generation && s.maintenance_allowed("harness_engine_update"))
                    .then(|| Self::client(cx).update_engine(call))
            }).map_err(|e| e.to_string())?.ok_or_else(|| tr(
                "Agent maintenance is no longer available. Reconnect and try again.",
                "La maintenance des agents n’est plus disponible. Reconnecte-toi et réessaie.",
            ).to_string())?;
            let program = read.await?;
            let follow = this
                .update(cx, |s, cx| {
                    if generation != s.rt.generation {
                        return None;
                    }
                    s.patch_setup(&name, cx, |st| {
                        st.program = Some(program);
                        st.program_error = None;
                    });
                    Some(s.follow_update(name.clone(), generation, cx))
                })
                .map_err(|e| e.to_string())?;
            if let Some(follow) = follow {
                follow.await;
            }
            Ok(())
        })
    }

    /// Connecte un compte (`harness_login`) et relit son lien jusqu'à la fin.
    pub fn sign_in(&mut self, engine: &str, account: &str, cx: &mut Context<Self>) -> Task<()> {
        let Some(descriptor) = self.descriptor_of(engine) else { return Task::ready(()) };
        if self.setup.get(engine).is_some_and(|s| s.op.is_some()) {
            return Task::ready(());
        }
        let client = Self::client(cx);
        let call = ProviderCall { provider: descriptor.provider.clone(), account: Some(account.to_string()) };
        let generation = self.rt.generation;
        self.patch_setup(engine, cx, |st| {
            st.op = Some(EngineOp::Login { account: account.to_string(), url: None, code: None });
            st.error = None;
        });
        let done = Rc::new(Cell::new(false));
        let login = client.login(LoginCall {
            provider: call.provider.clone(),
            account: call.account.clone(),
            email: None,
            login_method: descriptor.login_method(),
        });
        let by_code = descriptor.device_login();
        let engine = engine.to_string();
        let account = account.to_string();
        // Le lien n'existe qu'une fois affiché par le moteur : relu jusqu'à ce qu'il arrive.
        {
            let done = done.clone();
            let client = client.clone();
            let engine = engine.clone();
            let account = account.clone();
            cx.spawn(async move |this, cx| {
                loop {
                    let Ok((live, poll)) = this.update(cx, |s, _| (s.rt.generation == generation, s.setup_poll_ms)) else {
                        return;
                    };
                    if done.get() || !live {
                        return;
                    }
                    let url = client.login_url(call.clone()).await.ok().flatten();
                    if let Some(url) = url
                        && !done.get()
                    {
                        // Le harness publie le lien et son code ensemble : le lien lu, le code est là.
                        // Sans code, c'est une connexion par le navigateur.
                        let device = if by_code { client.login_device_code(call.clone()).await.ok().flatten() } else { None };
                        let (url, code) = match device {
                            Some(d) => (d.url, Some(d.code)),
                            None => (url, None),
                        };
                        let _ = this.update(cx, |s, cx| {
                            if s.rt.generation != generation {
                                return;
                            }
                            s.patch_setup(&engine, cx, |st| {
                                if let Some(EngineOp::Login { account: a, url: u, code: c }) = &mut st.op
                                    && *a == account
                                {
                                    *u = Some(url);
                                    *c = code;
                                }
                            });
                        });
                        return;
                    }
                    Self::pause(cx, poll).await;
                }
            })
            .detach();
        }
        cx.spawn(async move |this, cx| {
            let end = login.await;
            done.set(true);
            let connected = this
                .update(cx, |s, cx| {
                    if generation != s.rt.generation {
                        return false;
                    }
                    match end {
                        Ok(end) => {
                            s.patch_setup(&engine, cx, |st| st.op = None);
                            end == LoginEnd::Connected
                        }
                        Err(e) => {
                            s.patch_setup(&engine, cx, |st| {
                                st.op = None;
                                st.error = Some(e);
                            });
                            false
                        }
                    }
                })
                .unwrap_or(false);
            if connected {
                Self::load_view(&this, &descriptor, &account, generation, false, cx).await;
                // Un catalogue refusé faute de connexion se relit maintenant qu'elle est là.
                let _ = this.update(cx, |s, cx| {
                    if generation == s.rt.generation && s.model_errors.contains_key(&descriptor.id) {
                        s.load_models(&descriptor.id, true, None, cx).detach();
                    }
                });
            }
        })
    }

    /// Le code collé depuis la page de connexion (Claude).
    pub fn send_login_code(&mut self, engine: &str, account: &str, code: &str, cx: &mut Context<Self>) -> Task<bool> {
        let Some(descriptor) = self.descriptor_of(engine) else { return Task::ready(false) };
        let call = Self::client(cx).login_code(LoginCodeCall {
            provider: descriptor.provider,
            account: Some(account.to_string()),
            code: code.to_string(),
        });
        let engine = engine.to_string();
        cx.spawn(async move |this, cx| {
            let result = call.await;
            this.update(cx, |s, cx| {
                let ok = result.is_ok();
                s.patch_setup(&engine, cx, |st| st.error = result.err());
                ok
            })
            .unwrap_or(false)
        })
    }

    pub fn cancel_sign_in(&mut self, engine: &str, account: &str, cx: &mut Context<Self>) -> Task<()> {
        let Some(descriptor) = self.descriptor_of(engine) else { return Task::ready(()) };
        let call =
            Self::client(cx).login_cancel(ProviderCall { provider: descriptor.provider, account: Some(account.to_string()) });
        let engine = engine.to_string();
        cx.spawn(async move |this, cx| {
            if let Err(e) = call.await {
                let _ = this.update(cx, |s, cx| s.patch_setup(&engine, cx, |st| st.error = Some(e)));
            }
        })
    }

    pub fn sign_out(&mut self, engine: &str, account: &str, cx: &mut Context<Self>) -> Task<bool> {
        let Some(descriptor) = self.descriptor_of(engine) else { return Task::ready(false) };
        let account = account.to_string();
        let op = EngineOp::Account { account: Some(account.clone()), action: AccountAction::Logout };
        self.act(engine, op, cx, async move |this, generation, cx| {
            let call = ProviderCall { provider: descriptor.provider.clone(), account: Some(account.clone()) };
            let logout = this.update(cx, |_, cx| Self::client(cx).logout(call)).map_err(|e| e.to_string())?;
            logout.await?;
            Self::load_view(&this, &descriptor, &account, generation, false, cx).await;
            Ok(())
        })
    }

    /// Crée un compte puis lance sa connexion ; `false` si le harness a refusé.
    pub fn add_account(&mut self, engine: &str, name: &str, cx: &mut Context<Self>) -> Task<bool> {
        let Some(descriptor) = self.descriptor_of(engine) else { return Task::ready(false) };
        let created: Rc<std::cell::RefCell<Option<String>>> = Rc::default();
        let slot = created.clone();
        let call = AccountAddCall { engine: engine.to_string(), name: name.to_string() };
        let op = EngineOp::Account { account: None, action: AccountAction::Add };
        let task = self.act(engine, op, cx, async move |this, generation, cx| {
            let add = this.update(cx, |_, cx| Self::client(cx).add_engine_account(call)).map_err(|e| e.to_string())?;
            let account = add.await?;
            *slot.borrow_mut() = Some(account.id);
            let program = this
                .update(cx, |s, _| s.setup.get(&descriptor.id).and_then(|st| st.program.clone()))
                .map_err(|e| e.to_string())?;
            Self::load_accounts(&this, &descriptor, generation, program, false, cx).await;
            Ok(())
        });
        let engine = engine.to_string();
        cx.spawn(async move |this, cx| {
            let ok = task.await;
            let _ = this.update(cx, |s, cx| {
                // Un compte neuf est déconnecté : sa connexion suit.
                if ok && let Some(id) = created.borrow().clone() {
                    s.sign_in(&engine, &id, cx).detach();
                }
                if ok {
                    s.providers_follow(cx);
                }
            });
            ok
        })
    }

    pub fn rename_account(&mut self, engine: &str, account: &str, name: &str, cx: &mut Context<Self>) -> Task<bool> {
        let call = AccountRenameCall { engine: engine.to_string(), account: account.to_string(), name: name.to_string() };
        let op = EngineOp::Account { account: Some(account.to_string()), action: AccountAction::Rename };
        let engine_id = engine.to_string();
        self.act(engine, op, cx, async move |this, generation, cx| {
            let rename = this.update(cx, |_, cx| Self::client(cx).rename_engine_account(call.clone())).map_err(|e| e.to_string())?;
            let renamed = rename.await?;
            this.update(cx, |s, cx| {
                if generation == s.rt.generation {
                    s.patch_setup(&engine_id, cx, |st| {
                        if let Some(accounts) = &mut st.accounts {
                            for a in accounts.iter_mut().filter(|a| a.account.id == call.account) {
                                a.account = renamed.clone();
                            }
                        }
                    });
                }
                s.providers_follow(cx);
            })
            .map_err(|e| e.to_string())
        })
    }

    pub fn remove_account(&mut self, engine: &str, account: &str, cx: &mut Context<Self>) -> Task<bool> {
        let call = AccountRemoveCall { engine: engine.to_string(), account: account.to_string() };
        let op = EngineOp::Account { account: Some(account.to_string()), action: AccountAction::Remove };
        let engine_id = engine.to_string();
        self.act(engine, op, cx, async move |this, generation, cx| {
            let account = call.account.clone();
            let remove = this.update(cx, |_, cx| Self::client(cx).remove_engine_account(call)).map_err(|e| e.to_string())?;
            remove.await?;
            this.update(cx, |s, cx| {
                if generation == s.rt.generation {
                    s.patch_setup(&engine_id, cx, |st| {
                        if let Some(accounts) = &mut st.accounts {
                            accounts.retain(|a| a.account.id != account);
                        }
                        st.views.remove(&account);
                        st.view_errors.remove(&account);
                    });
                }
                s.providers_follow(cx);
            })
            .map_err(|e| e.to_string())
        })
    }

    pub fn dismiss_setup_error(&mut self, engine: &str, cx: &mut Context<Self>) {
        self.patch_setup(engine, cx, |st| st.error = None);
    }

    // ---------- fournisseurs ----------

    /// Lit les instances de fournisseur (une fois, sauf `force`).
    pub fn load_providers(&mut self, force: bool, cx: &mut Context<Self>) -> Task<()> {
        if self.is_bash() && !self.harness_offers("harness_provider_instances") {
            return Task::ready(());
        }
        let p = &self.providers;
        if p.loading || (!force && (p.instances.is_some() || p.error.is_some())) {
            return Task::ready(());
        }
        let generation = self.rt.generation;
        self.providers.loading = true;
        self.changed(cx);
        let read = Self::client(cx).provider_instances();
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return;
                }
                match result {
                    Ok(instances) => {
                        s.providers.instances = Some(instances);
                        s.providers.error = None;
                    }
                    Err(e) => s.providers.error = Some(e),
                }
                s.providers.loading = false;
                s.changed(cx);
            });
        })
    }

    /// Relit la liste ; garde l'ancienne si la relecture échoue (l'action a eu lieu).
    fn reload_providers(&mut self, generation: u64, cx: &mut Context<Self>) -> Task<()> {
        let read = Self::client(cx).provider_instances();
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return;
                }
                match result {
                    Ok(instances) => {
                        s.providers.instances = Some(instances);
                        s.providers.error = None;
                    }
                    Err(e) => s.providers.error = Some(e),
                }
                s.changed(cx);
            });
        })
    }

    /// Un compte est une instance : la liste des fournisseurs, si elle est lue, suit.
    fn providers_follow(&mut self, cx: &mut Context<Self>) {
        if self.providers.instances.is_some() && self.providers.op.is_none() {
            self.reload_providers(self.rt.generation, cx).detach();
        }
    }

    /// Un abonnement est un compte : les comptes du moteur (page du moteur) suivent.
    fn accounts_follow(&mut self, driver: &str, cx: &mut Context<Self>) {
        if self.setup.contains_key(driver) {
            self.load_setup(driver, true, cx).detach();
        }
    }

    /// Une action sur les instances : son opération pendant l'appel, son refus (sans le secret) ensuite.
    fn act_on_providers<T: 'static>(
        &mut self,
        op: ProviderOp,
        secret: Option<String>,
        call: HarnessFuture<T>,
        cx: &mut Context<Self>,
    ) -> Task<Option<T>> {
        if self.providers.op.is_some() {
            return Task::ready(None);
        }
        let generation = self.rt.generation;
        self.providers.op = Some(op.clone());
        self.providers.action_error = None;
        self.changed(cx);
        cx.spawn(async move |this, cx| {
            let result = call.await;
            this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return result.ok();
                }
                if s.providers.op.as_ref() == Some(&op) {
                    s.providers.op = None;
                }
                let out = match result {
                    Ok(v) => Some(v),
                    Err(e) => {
                        s.providers.action_error = Some(scrub(&e, secret.as_deref()));
                        None
                    }
                };
                s.changed(cx);
                out
            })
            .ok()
            .flatten()
        })
    }

    /// Ajoute une instance ; la clé éventuelle ne fait que traverser. Rend l'instance, ou `None` si refusée.
    pub fn add_provider_instance(&mut self, add: InstanceAdd, cx: &mut Context<Self>) -> Task<Option<InstanceView>> {
        let generation = self.rt.generation;
        let secret = add.api_key.clone();
        let op = ProviderOp::Add { driver: add.driver.clone() };
        let call = Self::client(cx).add_provider_instance(add);
        let task = self.act_on_providers(op, secret, call, cx);
        cx.spawn(async move |this, cx| {
            let added = task.await?;
            let reload = this
                .update(cx, |s, cx| (generation == s.rt.generation).then(|| s.reload_providers(generation, cx)))
                .ok()
                .flatten()?;
            reload.await;
            if added.legacy_account.is_some() {
                let _ = this.update(cx, |s, cx| s.accounts_follow(&added.driver, cx));
            }
            Some(added)
        })
    }

    /// Renomme, (dés)active ou remplace la clé d'une instance ; `false` si refusé.
    pub fn update_provider_instance(&mut self, update: InstanceUpdate, cx: &mut Context<Self>) -> Task<bool> {
        let generation = self.rt.generation;
        let secret = update.api_key.clone();
        let label_changed = update.label.is_some();
        let op = ProviderOp::Update { instance: update.instance.clone() };
        let call = Self::client(cx).update_provider_instance(update);
        let task = self.act_on_providers(op, secret, call, cx);
        cx.spawn(async move |this, cx| {
            let Some(changed) = task.await else { return false };
            this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return false;
                }
                if let Some(list) = &mut s.providers.instances {
                    for v in list.iter_mut().filter(|v| v.id == changed.id) {
                        *v = changed.clone();
                    }
                }
                s.changed(cx);
                if changed.legacy_account.is_some() && label_changed {
                    s.accounts_follow(&changed.driver, cx);
                }
                true
            })
            .unwrap_or(false)
        })
    }

    pub fn remove_provider_instance(&mut self, instance: &str, cx: &mut Context<Self>) -> Task<bool> {
        let generation = self.rt.generation;
        let removed = self.providers.instances.as_ref().and_then(|l| l.iter().find(|v| v.id == instance).cloned());
        let op = ProviderOp::Remove { instance: instance.to_string() };
        let call = Self::client(cx).remove_provider_instance(InstanceRemoveCall { instance: instance.to_string() });
        let task = self.act_on_providers(op, None, call, cx);
        let instance = instance.to_string();
        cx.spawn(async move |this, cx| {
            if task.await.is_none() {
                return false;
            }
            this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return false;
                }
                if let Some(list) = &mut s.providers.instances {
                    list.retain(|v| v.id != instance);
                }
                s.changed(cx);
                if let Some(removed) = removed.filter(|r| r.legacy_account.is_some()) {
                    s.accounts_follow(&removed.driver, cx);
                }
                true
            })
            .unwrap_or(false)
        })
    }

    /// Ajoute une instance compatible OpenAI ; la clé ne fait que traverser.
    pub fn add_provider_endpoint(&mut self, add: EndpointAdd, cx: &mut Context<Self>) -> Task<Option<InstanceView>> {
        let generation = self.rt.generation;
        let secret = Some(add.api_key.clone());
        let op = ProviderOp::Add { driver: "openai-compatible".into() };
        let call = Self::client(cx).add_provider_endpoint(add);
        let task = self.act_on_providers(op, secret, call, cx);
        cx.spawn(async move |this, cx| {
            let added = task.await?;
            let reload = this
                .update(cx, |s, cx| (generation == s.rt.generation).then(|| s.reload_providers(generation, cx)))
                .ok()
                .flatten()?;
            reload.await;
            Some(added)
        })
    }

    pub fn dismiss_providers_error(&mut self, cx: &mut Context<Self>) {
        self.providers.action_error = None;
        self.changed(cx);
    }

    /// Même choix de projets pour une session, une planification et les serveurs MCP. Un
    /// dossier réel peut porter le même nom ou le même chemin qu'un dépôt de démonstration.
    pub fn known_repos(&self, cx: &App) -> Vec<KnownRepo> {
        // Le daemon Bash peut vivre sur un hôte Linux distant. Seules ses sessions
        // attestent un chemin sur cet hôte, jamais les projets du profil local.
        if self.bash_paths_remote() {
            return project_repos(self.tasks.values(), &[], false);
        }
        let demo = current_harness_client(cx).is_some_and(|client| client.mock().is_some());
        project_repos(self.tasks.values(), &self.projects, demo)
    }

    // ---------- serveurs MCP ----------

    fn mcp_folders(&self, cx: &App) -> Vec<String> {
        self.known_repos(cx).into_iter().map(|r| r.path).collect()
    }

    /// Après une action réussie : relire, et dire un échec de relecture sans annuler l'action.
    fn reread_mcp(&mut self, generation: u64, cx: &mut Context<Self>) -> Task<()> {
        self.reload_mcp(generation, self.mcp_folders(cx), cx)
    }

    /// Lit les serveurs MCP une fois par liste de projets, sauf `force`.
    pub fn load_mcp(&mut self, force: bool, cx: &mut Context<Self>) -> Task<()> {
        if self.is_bash() && !self.harness_offers("harness_mcp_servers") {
            return Task::ready(());
        }
        let folders = self.mcp_folders(cx);
        if self.mcp.folders.as_deref() == Some(folders.as_slice())
            && (self.mcp.loading || (!force && (self.mcp.settings.is_some() || self.mcp.error.is_some())))
        {
            return Task::ready(());
        }
        self.reload_mcp(self.rt.generation, folders, cx)
    }

    fn reload_mcp(&mut self, generation: u64, folders: Vec<String>, cx: &mut Context<Self>) -> Task<()> {
        if self.mcp.folders.as_deref() != Some(folders.as_slice()) {
            self.mcp.settings = None;
            self.mcp.error = None;
        }
        let request: Arc<[String]> = folders.clone().into();
        self.mcp.folders = Some(request.clone());
        self.mcp.loading = true;
        self.changed(cx);
        let read = Self::client(cx).mcp_servers(McpServersCall { folders: Some(folders) });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation || !s.mcp.folders.as_ref().is_some_and(|latest| Arc::ptr_eq(latest, &request)) {
                    return;
                }
                match result {
                    Ok(settings) => {
                        s.mcp.settings = Some(settings);
                        s.mcp.error = None;
                    }
                    Err(e) => s.mcp.error = Some(e),
                }
                s.mcp.loading = false;
                s.changed(cx);
            });
        })
    }

    fn act_on_mcp(&mut self, op: McpOp, call: HarnessFuture<()>, forget_probe: Option<String>, cx: &mut Context<Self>) -> Task<bool> {
        if self.mcp.op.is_some() {
            return Task::ready(false);
        }
        let generation = self.rt.generation;
        self.mcp.op = Some(op.clone());
        self.mcp.action_error = None;
        self.changed(cx);
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let reread = this
                .update(cx, |s, cx| {
                    if generation != s.rt.generation {
                        return None;
                    }
                    match &result {
                        Ok(()) => {
                            if let Some(name) = &forget_probe {
                                s.mcp.probes.remove(name);
                            }
                            Some(s.reread_mcp(generation, cx))
                        }
                        Err(e) => {
                            s.mcp.action_error = Some(e.clone());
                            None
                        }
                    }
                })
                .ok()
                .flatten();
            if let Some(reread) = reread {
                reread.await;
            }
            let _ = this.update(cx, |s, cx| {
                if generation == s.rt.generation && s.mcp.op.as_ref() == Some(&op) {
                    s.mcp.op = None;
                    s.changed(cx);
                }
            });
            result.is_ok()
        })
    }

    pub fn add_mcp_server(&mut self, name: &str, config: McpServerConfig, cx: &mut Context<Self>) -> Task<bool> {
        let server = McpAddCall { name: name.to_string(), config };
        let client = Self::client(cx);
        let call = if self.rpc_protocol == Some(4) {
            client.add_mcp_server_orcharness(server)
        } else {
            client.add_mcp_server(server)
        };
        self.act_on_mcp(McpOp::Add, call, None, cx)
    }

    pub fn remove_mcp_server(&mut self, name: &str, cx: &mut Context<Self>) -> Task<bool> {
        let call = Self::client(cx).remove_mcp_server(McpNameCall { name: name.to_string() });
        self.act_on_mcp(McpOp::Remove { name: name.to_string() }, call, Some(name.to_string()), cx)
    }

    /// (Dés)active un serveur : l'ancien test ne dit plus rien de lui.
    pub fn enable_mcp_server(&mut self, name: &str, enabled: bool, cx: &mut Context<Self>) -> Task<bool> {
        let call = Self::client(cx).enable_mcp_server(McpEnableCall { name: name.to_string(), enabled });
        self.act_on_mcp(McpOp::Enable { name: name.to_string() }, call, Some(name.to_string()), cx)
    }

    /// Teste un serveur de l'utilisateur ; plusieurs tests peuvent tourner à la fois.
    pub fn probe_mcp_server(&mut self, name: &str, cx: &mut Context<Self>) -> Task<()> {
        if self.mcp.probes.get(name) == Some(&ProbeSlot::Running) {
            return Task::ready(());
        }
        let generation = self.rt.generation;
        self.mcp.probes.insert(name.to_string(), ProbeSlot::Running);
        self.changed(cx);
        let call = Self::client(cx).probe_mcp_server(McpNameCall { name: name.to_string() });
        let name = name.to_string();
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return;
                }
                let slot = match result {
                    Ok(probe) => ProbeSlot::Done(probe),
                    Err(e) => ProbeSlot::Error(e),
                };
                s.mcp.probes.insert(name, slot);
                s.changed(cx);
            });
        })
    }

    pub fn dismiss_mcp_error(&mut self, cx: &mut Context<Self>) {
        self.mcp.action_error = None;
        self.changed(cx);
    }

    // ---------- places ----------

    /// Lit les places des moteurs (une fois, sauf `force`).
    pub fn load_places(&mut self, force: bool, cx: &mut Context<Self>) -> Task<()> {
        if self.is_bash() && !self.harness_offers("harness_engine_places") {
            return Task::ready(());
        }
        if self.rt.loading_places || (!force && (self.places.view.is_some() || self.places.error.is_some())) {
            return Task::ready(());
        }
        self.rt.loading_places = true;
        let generation = self.rt.generation;
        self.places.loading = true;
        self.changed(cx);
        let read = Self::client(cx).engine_places();
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return;
                }
                match result {
                    Ok(view) => {
                        s.places.view = Some(view);
                        s.places.error = None;
                    }
                    Err(e) => s.places.error = Some(e),
                }
                s.rt.loading_places = false;
                s.places.loading = false;
                s.changed(cx);
            });
        })
    }

    /// Enregistre la limite d'un moteur (`None` : sans limite) ; la dernière demandée gagne.
    pub fn set_engine_limit(&mut self, engine: &str, limit: Option<u32>, cx: &mut Context<Self>) -> Task<bool> {
        let generation = self.rt.generation;
        // Déjà en cours pour ce moteur : la nouvelle valeur part dès que la précédente a répondu.
        let busy = self.places.saving.contains_key(engine);
        self.rt.wanted_limits.insert(engine.to_string(), limit);
        self.places.saving.insert(engine.to_string(), limit);
        self.places.action_errors.remove(engine);
        self.changed(cx);
        if busy {
            return Task::ready(true);
        }
        let engine = engine.to_string();
        cx.spawn(async move |this, cx| {
            let mut ok = true;
            loop {
                let Ok(next) = this.update(cx, |s, cx| {
                    if generation != s.rt.generation {
                        return None;
                    }
                    let next = s.rt.wanted_limits.remove(&engine)?;
                    Some(Self::client(cx).set_engine_limit(EngineLimitCall { engine: engine.clone(), limit: next }))
                }) else {
                    return false;
                };
                let Some(call) = next else { break };
                let result = call.await;
                ok = result.is_ok();
                let _ = this.update(cx, |s, cx| {
                    if generation != s.rt.generation {
                        return;
                    }
                    match result {
                        Ok(view) => {
                            s.places.view = Some(view);
                            s.places.error = None;
                        }
                        Err(e) => {
                            s.places.action_errors.insert(engine.clone(), e);
                        }
                    }
                    s.changed(cx);
                });
            }
            let _ = this.update(cx, |s, cx| {
                if generation == s.rt.generation {
                    s.places.saving.remove(&engine);
                    s.changed(cx);
                }
            });
            ok
        })
    }

    pub fn dismiss_places_error(&mut self, engine: &str, cx: &mut Context<Self>) {
        self.places.action_errors.remove(engine);
        self.changed(cx);
    }

    // ---------- budget partagé ----------

    /// Lit le budget partagé d'une tâche (une fois, sauf `force`), seulement si le harness
    /// annonce `harness_budget_pool` (AC-5.1).
    pub fn load_budget(&mut self, task_id: &str, force: bool, cx: &mut Context<Self>) -> Task<()> {
        if self.is_bash() {
            return Task::ready(());
        }
        let current = self.budgets.get(task_id);
        if current.is_some_and(|b| b.loading) || (!force && current.is_some_and(|b| b.pool.is_some() || b.error.is_some())) {
            return Task::ready(());
        }
        if !self.budget_readable() {
            // Le budget déjà lu reste affiché ; sans lui, le refus se dit à la place de l'attente.
            let slot = self.budgets.entry(task_id.to_string()).or_default();
            if slot.pool.is_none() {
                slot.error = Some(budget_unavailable().into());
                self.changed(cx);
            }
            return Task::ready(());
        }
        let generation = self.rt.generation;
        self.budgets.entry(task_id.to_string()).or_default().loading = true;
        self.changed(cx);
        let read = Self::client(cx).budget_pool(TaskCall::new(task_id));
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return;
                }
                let slot = s.budgets.entry(task_id).or_default();
                match result {
                    Ok(pool) => {
                        slot.pool = Some(pool);
                        slot.error = None;
                    }
                    Err(e) => slot.error = Some(e),
                }
                slot.loading = false;
                s.changed(cx);
            });
        })
    }

    /// Remplace les plafonds (`None` : aucun) ; les deux à `None` les lèvent. `false` si refusé.
    /// Vérifié à chaque appel, panneau déjà ouvert compris : `harness_budget_set` et la lecture
    /// du budget partagé doivent être annoncés sur le lien en service (AC-5.1).
    pub fn set_budget(&mut self, task_id: &str, tokens: Option<u64>, usd: Option<f64>, cx: &mut Context<Self>) -> Task<bool> {
        if self.budgets.get(task_id).is_some_and(|b| b.saving) {
            return Task::ready(false);
        }
        if !self.budget_editable() {
            self.budgets.entry(task_id.to_string()).or_default().action_error = Some(budget_read_only().into());
            self.changed(cx);
            return Task::ready(false);
        }
        let generation = self.rt.generation;
        let slot = self.budgets.entry(task_id.to_string()).or_default();
        slot.saving = true;
        slot.action_error = None;
        self.changed(cx);
        let call = Self::client(cx).set_budget(BudgetSet { task_id: task_id.to_string(), tokens, usd, shared: true });
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let result = call.await;
            this.update(cx, |s, cx| {
                let ok = result.is_ok();
                if generation != s.rt.generation {
                    // Lien perdu en vol : l'effet est incertain, rien n'est rejoué. Le panneau
                    // resté ouvert n'attend plus et invite à relire. Un lien rétabli a vidé
                    // les budgets : un enregistrement en cours y est d'une autre génération.
                    let lost = !matches!(s.link, HarnessLink::Ready);
                    if let Some(slot) = s.budgets.get_mut(&task_id).filter(|slot| lost && slot.saving) {
                        slot.saving = false;
                        slot.action_error = Some(budget_uncertain().into());
                        s.changed(cx);
                    }
                    return false;
                }
                let slot = s.budgets.entry(task_id).or_default();
                match result {
                    Ok(pool) => {
                        slot.pool = Some(pool);
                        slot.error = None;
                    }
                    Err(e) => slot.action_error = Some(e),
                }
                slot.saving = false;
                s.changed(cx);
                ok
            })
            .unwrap_or(false)
        })
    }

    pub fn dismiss_budget_error(&mut self, task_id: &str, cx: &mut Context<Self>) {
        self.budgets.entry(task_id.to_string()).or_default().action_error = None;
        self.changed(cx);
    }

    // ---------- confiance ----------

    /// Une décision change aussi ce que « Serveurs MCP » dit des projets : même registre côté harness.
    fn trust_follow(&mut self, generation: u64, cx: &mut Context<Self>) -> Task<()> {
        let trust = self.read_trust(true, false, cx);
        let mcp = self.mcp.settings.is_some().then(|| self.reread_mcp(generation, cx));
        cx.spawn(async move |_, _| {
            trust.await;
            if let Some(mcp) = mcp {
                mcp.await;
            }
        })
    }

    /// Lit les décisions de confiance (une fois, sauf `force`).
    pub fn load_trust(&mut self, force: bool, cx: &mut Context<Self>) -> Task<()> {
        if self.is_bash() && !self.harness_offers("harness_trusted_projects") {
            return Task::ready(());
        }
        // Une réponse en conflit ne vaut pas lecture de la révision courante.
        let cached = !self.preview.trust_stale && (self.trust.projects.is_some() || self.trust.error.is_some());
        if self.trust.loading || (!force && cached) {
            return Task::ready(());
        }
        self.trust.loading = true;
        self.changed(cx);
        self.read_trust(true, true, cx)
    }

    /// Une action sur la confiance : son opération pendant l'appel, son refus tel quel ensuite.
    fn act_on_trust<T: 'static>(&mut self, op: TrustOp, call: impl FnOnce(HarnessClient) -> HarnessFuture<T> + 'static,
        approved: Option<fn(&T) -> Option<&str>>, cx: &mut Context<Self>) -> Task<Option<T>>
    {
        if self.trust.op.is_some() {
            return Task::ready(None);
        }
        let client = Self::client(cx);
        let generation = self.rt.generation;
        let wait = self.preview.trust_read.take();
        self.trust.op = Some(op.clone());
        self.trust.action_error = None;
        self.changed(cx);
        cx.spawn(async move |this, cx| {
            // Le transport peut envoyer la demande dès sa construction. Sous Bash,
            // laisser la liste terminer la vérification du Kernel avant cet envoi.
            if let Some(wait) = wait {
                let _ = wait.await;
            }
            let owner = this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return None;
                }
                if !client.same(&Self::client(cx)) || s.preview.needs_trust_identity() {
                    s.trust.op = None;
                    s.trust.action_error = Some(tr(
                        "Cannot verify the harness profile. Refresh projects and try again.",
                        "Impossible de vérifier le profil du harness. Relis les projets et réessaie.",
                    ).into());
                    s.changed(cx);
                    return None;
                }
                if matches!(op, TrustOp::Trust { .. }) {
                    s.preview.trust_changing();
                }
                Some(s.preview.trust_key())
            }).ok()??;
            let result = call(client).await;
            if let (Ok(view), Some(project)) = (&result, approved)
                && let Some(path) = project(view)
            {
                this.update(cx, |s, cx| s.preview.observe_root(owner, path, cx)).ok()?.await;
            }
            this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return None;
                }
                if s.trust.op.as_ref() == Some(&op) {
                    s.trust.op = None;
                }
                let out = match result {
                    Ok(v) => Some(v),
                    Err(e) => {
                        s.trust.action_error = Some(e);
                        None
                    }
                };
                s.changed(cx);
                out
            })
            .ok()
            .flatten()
        })
    }

    /// Lit ce que déclare le projet d'un dossier, pour décider ; `None` si refusé.
    pub fn read_project_trust(&mut self, folder: &str, cx: &mut Context<Self>) -> Task<Option<ProjectTrust>> {
        if self.is_bash() && !self.harness_offers("harness_project_trust") {
            return Task::ready(None);
        }
        self.trust.reading = None;
        let params = ProjectTrustCall { folder: folder.to_string() };
        let call = move |client: HarnessClient| client.project_trust(params);
        let task = self.act_on_trust(TrustOp::Read { folder: folder.to_string() }, call, Some(|view| {
            (view.state == TrustState::Trusted || !view.trusted.is_empty() || view.decided_at_ms.is_some())
                .then_some(view.project.as_str())
        }), cx);
        cx.spawn(async move |this, cx| {
            let read = task.await;
            if let Some(read) = &read {
                let _ = this.update(cx, |s, cx| {
                    s.trust.reading = Some(read.clone());
                    s.changed(cx);
                });
            }
            read
        })
    }

    /// Oublie le dossier lu.
    pub fn clear_project_read(&mut self, cx: &mut Context<Self>) {
        self.trust.reading = None;
        self.changed(cx);
    }

    /// Approuve les déclarations lues (`digests`) du projet d'un dossier ; `false` si refusé.
    pub fn trust_project(&mut self, folder: &str, digests: Vec<String>, cx: &mut Context<Self>) -> Task<bool> {
        let generation = self.rt.generation;
        let params = TrustProjectCall { folder: folder.to_string(), digests };
        let call = move |client: HarnessClient| client.trust_project(params);
        let task = self.act_on_trust(TrustOp::Trust { project: folder.to_string() }, call, Some(|view| Some(&view.project)), cx);
        cx.spawn(async move |this, cx| {
            let Some(view) = task.await else { return false };
            let follow = this
                .update(cx, |s, cx| {
                    if generation != s.rt.generation {
                        return None;
                    }
                    s.preview.trust_changing();
                    if s.trust.reading.is_some() {
                        s.trust.reading = Some(view);
                    }
                    s.changed(cx);
                    Some(s.trust_follow(generation, cx))
                })
                .ok()
                .flatten();
            if let Some(follow) = follow {
                follow.await;
            }
            true
        })
    }

    /// Retire la confiance d'un projet (ses sessions sont arrêtées et fermées par le harness).
    pub fn distrust_project(&mut self, project: &str, cx: &mut Context<Self>) -> Task<bool> {
        let generation = self.rt.generation;
        let params = DistrustProjectCall { project: project.to_string() };
        let call = move |client: HarnessClient| client.distrust_project(params);
        let task = self.act_on_trust(TrustOp::Distrust { project: project.to_string() }, call, None, cx);
        let project = project.to_string();
        cx.spawn(async move |this, cx| {
            if task.await.is_none() {
                return false;
            }
            let follow = this
                .update(cx, |s, cx| {
                    if generation != s.rt.generation {
                        return None;
                    }
                    // Sans attendre la relecture : la ligne part tout de suite.
                    if let Some(list) = &mut s.trust.projects {
                        list.retain(|p| p.project != project);
                    }
                    s.changed(cx);
                    Some(s.trust_follow(generation, cx))
                })
                .ok()
                .flatten();
            if let Some(follow) = follow {
                follow.await;
            }
            true
        })
    }

    pub fn dismiss_trust_error(&mut self, cx: &mut Context<Self>) {
        self.trust.action_error = None;
        self.changed(cx);
    }

    // ---------- drapeaux ----------

    /// Lit les drapeaux (une fois, sauf `force`).
    pub fn load_flags(&mut self, force: bool, cx: &mut Context<Self>) -> Task<()> {
        if self.is_bash() && !self.harness_offers("harness_flags") {
            return Task::ready(());
        }
        if self.flags.loading || (!force && (self.flags.flags.is_some() || self.flags.error.is_some())) {
            return Task::ready(());
        }
        let generation = self.rt.generation;
        self.flags.loading = true;
        self.changed(cx);
        let read = Self::client(cx).flags();
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return;
                }
                match result {
                    Ok(flags) => {
                        s.flags.flags = Some(flags);
                        s.flags.error = None;
                    }
                    Err(e) => s.flags.error = Some(e),
                }
                s.flags.loading = false;
                s.changed(cx);
            });
        })
    }

    /// Écrit un drapeau réglable dans `flags.json` (`None` : retour au défaut) ; `false` si refusé.
    pub fn set_flag(&mut self, name: &str, on: Option<bool>, cx: &mut Context<Self>) -> Task<bool> {
        if self.flags.saving.is_some() {
            return Task::ready(false);
        }
        let generation = self.rt.generation;
        self.flags.saving = Some(name.to_string());
        self.flags.action_error = None;
        self.changed(cx);
        let client = Self::client(cx);
        let call = client.set_flag(FlagSet { name: name.to_string(), on });
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let read = this
                .update(cx, |s, cx| {
                    if generation != s.rt.generation {
                        return None;
                    }
                    s.flags.saving = None;
                    let ok = match result {
                        Ok(flags) => {
                            s.flags.flags = Some(flags);
                            s.flags.error = None;
                            true
                        }
                        Err(e) => {
                            s.flags.action_error = Some(e);
                            false
                        }
                    };
                    s.changed(cx);
                    // Un module lu « sans redémarrage » : la liste des fournisseurs suit, et le registre aussi.
                    if ok {
                        s.providers_follow(cx);
                    }
                    // Numérotée comme les autres lectures des moteurs (état activé confirmé). Sous
                    // Bash, comme `read_engines` : les moteurs des sessions par Bash, adaptés, et
                    // ceux de la machine par le Kernel d'à côté, que le drapeau a pu changer.
                    ok.then(|| {
                        s.rt.next_engines_read += 1;
                        let beside = s.is_bash() && s.harness_offers("harness_engine_accounts");
                        (s.rt.next_engines_read - 1, s.is_bash(), beside)
                    })
                })
                .ok()
                .flatten();
            let ok = read.is_some();
            if let Some((ticket, bash, beside)) = read {
                let engines = if bash { client.bash_engines() } else { client.engines() };
                let machine = async {
                    match beside {
                        true => Some(client.machine_engines().await),
                        false => None,
                    }
                };
                let (engines, machine) = futures::join!(engines, machine);
                let _ = this.update(cx, |s, cx| {
                    // Partie avant une lecture déjà publiée (après un enregistrement, par
                    // exemple) : sa liste, plus ancienne, est écartée. Illisible : les listes
                    // en place restent, le drapeau est enregistré.
                    let Ok(engines) = engines else { return };
                    if generation != s.rt.generation || !s.accept_engines_read(ticket) {
                        return;
                    }
                    s.engines = engines;
                    if let Some(Ok(machine)) = machine {
                        s.machine_engines = machine;
                    }
                    s.settings_page = resolve_settings_page(&s.settings_page, s.settings_engines());
                    s.keep_confirmed_engines(ticket);
                    // Le registre vient d'être lu : un refus ou une attente d'avant ne bloque plus
                    // la nouvelle session. Une lecture en vol, elle, conclut à sa fin.
                    if s.rt.engines_reading.as_ref().is_none_or(|(g, _)| *g != generation) {
                        s.engines_read = EnginesRead::Loaded;
                    }
                    s.changed(cx);
                });
            }
            ok
        })
    }

    /// `runtime.goal` ou `plan.auto-advance` dans `flags.json` (commande d'inser) ; relit les
    /// drapeaux. Ce qui a été écrit, ou `None` si refusé (`flags.action_error`, tel quel).
    pub fn set_flag_file(&mut self, name: &str, on: Option<bool>, cx: &mut Context<Self>) -> Task<Option<FlagFileWritten>> {
        let client = Self::client(cx);
        self.confirm_flag_file(&client, name, on, cx)
    }

    /// La confirmation appartient à la connexion qui a affiché le chemin.
    pub fn confirm_flag_file(&mut self, client: &HarnessClient, name: &str, on: Option<bool>, cx: &mut Context<Self>) -> Task<Option<FlagFileWritten>> {
        self.confirm_flag_file_at(client, name, on, None, cx)
    }

    pub fn confirm_flag_file_at(&mut self, client: &HarnessClient, name: &str, on: Option<bool>, file: Option<&str>, cx: &mut Context<Self>) -> Task<Option<FlagFileWritten>> {
        if !client.same(&Self::client(cx)) {
            self.flags.action_error = Some(tr("The harness changed. Check the thread before trying again.",
                "Le harness a changé. Vérifie le fil avant de réessayer.").into());
            self.changed(cx);
            return Task::ready(None);
        }
        if self.flags.saving.is_some() {
            return Task::ready(None);
        }
        let generation = self.rt.generation;
        self.flags.saving = Some(name.to_string());
        self.flags.action_error = None;
        self.changed(cx);
        let change = FlagSet { name: name.to_string(), on };
        let call = match file {
            Some(path) => client.set_flag_file_at(change, path),
            None => client.set_flag_file(change),
        };
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let reload = this
                .update(cx, |s, cx| {
                    if generation != s.rt.generation {
                        return Err(None);
                    }
                    s.flags.saving = None;
                    match result {
                        Ok(written) => {
                            s.changed(cx);
                            Ok((written, s.load_flags(true, cx)))
                        }
                        Err(e) => {
                            s.flags.action_error = Some(e);
                            s.changed(cx);
                            Err(None)
                        }
                    }
                })
                .unwrap_or(Err(None::<()>));
            match reload {
                Ok((written, task)) => {
                    task.await;
                    Some(written)
                }
                Err(_) => None,
            }
        })
    }

    pub fn dismiss_flags_error(&mut self, cx: &mut Context<Self>) {
        self.flags.action_error = None;
        self.changed(cx);
    }

    // ---------- objectifs ----------

    /// Relit l'objectif d'une session (`harness_goal_get`) ; un échec garde le dernier lu.
    pub fn refresh_goal(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        if self.is_bash() {
            return Task::ready(());
        }
        let generation = self.rt.generation;
        let read = Self::client(cx).goal_get(TaskCall::new(task_id));
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            // Illisible (harness d'avant les objectifs, lien perdu) : la carte garde ce qu'elle montrait.
            let Ok(goal) = read.await else { return };
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation || !s.tasks.contains_key(&task_id) {
                    return;
                }
                // Une relecture réussie lève l'incertitude d'une définition perdue (US29).
                if let Some(track) = s.goal_tracks.get_mut(&task_id) {
                    track.uncertain = false;
                    track.sent = None;
                    track.read_ms = Some(crate::now_ms());
                }
                s.goals.entry(task_id).or_default().goal = goal;
                s.changed(cx);
            });
        })
    }

    /// Un bouton de la carte, ou `/goal pause|reprendre|effacer` : `harness_goal_control`.
    /// Reprendre relit d'abord l'état réel (US29, `store::goals`) ; le harness rouvre ensuite une
    /// session fermée, un plus ancien (`goalProtocol: 1`) par le message `/goal reprendre`. Rend
    /// `None`, ou le refus dit dans la langue de la fenêtre, aussi dans `goals[task_id].error`.
    pub fn goal_action(&mut self, task_id: &str, action: GoalAction, cx: &mut Context<Self>) -> Task<Option<String>> {
        if self.is_bash() {
            return Task::ready(Some(tr("Goals are unavailable with Bash.", "Les objectifs sont indisponibles avec Bash.").into()));
        }
        let Some(task) = self.tasks.get(task_id).cloned() else {
            return Task::ready(Some(tr_format!("Unknown session: {task_id}", "session inconnue : {task_id}")));
        };
        if self.goals.get(task_id).is_some_and(|g| g.acting.is_some()) {
            return Task::ready(None);
        }
        if action == GoalAction::Resume {
            return self.recheck_goal_action(task_id, action, matches!(task.state, TaskState::Closed | TaskState::Failed), cx);
        }
        self.control_goal(task_id, action, cx)
    }

    /// Une session fermée reprend son objectif par le message `/goal reprendre`, après relecture.
    pub(super) fn resume_goal_by_message(&mut self, task_id: &str, cx: &mut Context<Self>) -> Option<String> {
        // Le modèle que montre le compositeur (celui du moteur du message).
        let shown = self.task_choice(task_id);
        self.goals.entry(task_id.to_string()).or_default().error = None;
        self.changed(cx);
        let queued = self.queue_message(
            task_id,
            ComposedMessage {
                text: "/goal reprendre".into(),
                files: Vec::new(),
                mode: None,
                choice: TurnChoice { model: shown.model, effort: shown.effort, fast: None },
            },
            cx,
        );
        if queued { None } else { Some(tr("message not sent", "message non envoyé").to_string()) }
    }

    /// `harness_goal_control`, puis relecture.
    pub(super) fn control_goal(&mut self, task_id: &str, action: GoalAction, cx: &mut Context<Self>) -> Task<Option<String>> {
        let generation = self.rt.generation;
        let slot = self.goals.entry(task_id.to_string()).or_default();
        let mut call = GoalControl::new(task_id, action);
        if self.session_protocols.goal_identity_protocol == Some(1) {
            call.expected_goal_id = slot.goal.as_ref().map(|g| g.id.clone());
        }
        slot.acting = Some(action);
        slot.error = None;
        self.changed(cx);
        if self.goal_reopens() {
            call.attended = (action == GoalAction::Resume).then_some(true);
            call.idempotency_key = Some(crate::harness::turn_history::fresh_key("goal-control"));
        }
        let call = Self::client(cx).goal_control(call);
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let result = call.await;
            this.update(cx, |s, cx| {
                let result = result.map_err(|e| goal_call_error(&e));
                if generation != s.rt.generation || !s.tasks.contains_key(&task_id) {
                    return result.err();
                }
                let slot = s.goals.entry(task_id.clone()).or_default();
                slot.acting = None;
                let out = match result {
                    Ok(goal) => {
                        slot.goal = Some(goal);
                        None
                    }
                    Err(e) => {
                        slot.error = Some(e.clone());
                        Some(e)
                    }
                };
                s.changed(cx);
                s.refresh_goal(&task_id, cx).detach();
                out
            })
            .unwrap_or_else(|e| Some(e.to_string()))
        })
    }

    /// État local de la pastille, indépendant de la fenêtre et du protocole du harness.
    pub fn arm_goal_draft(&mut self, task_id: &str, armed: bool, cx: &mut Context<Self>) {
        if self.tasks.contains_key(task_id) {
            crate::compose::drafts::DraftsStore::global(cx).update(cx, |d, cx| d.set_goal_mode(task_id, armed, cx));
        }
    }

    /// Le premier objectif de la session a été confirmé (AC-1.2).
    pub fn confirm_goal(&mut self, task_id: &str, cx: &mut Context<Self>) {
        self.goals_confirmed.insert(task_id.to_string());
        self.changed(cx);
    }

    pub fn dismiss_goal_error(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if let Some(slot) = self.goals.get_mut(task_id)
            && slot.error.is_some()
        {
            slot.error = None;
            self.changed(cx);
        }
    }

    // ---------- modules expérimentaux ----------

    fn module_state(&self, key: ModuleKey) -> (bool, bool, bool) {
        match key {
            ModuleKey::Fallbacks => (self.fallbacks.loading, self.fallbacks.view.is_some(), self.fallbacks.error.is_some()),
            ModuleKey::Secrets => (self.secrets.loading, self.secrets.view.is_some(), self.secrets.error.is_some()),
            ModuleKey::Schedules => (self.schedules.loading, self.schedules.view.is_some(), self.schedules.error.is_some()),
        }
    }

    /// Lit le fichier d'un module (une fois, sauf `force`) ; un drapeau coupé est un refus comme un autre.
    fn load_module<V: 'static>(
        &mut self,
        key: ModuleKey,
        force: bool,
        read: fn(&HarnessClient) -> HarnessFuture<V>,
        apply: fn(&mut Self, Option<Result<V, String>>),
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let (loading, has_view, has_error) = self.module_state(key);
        if loading || (!force && (has_view || has_error)) {
            return Task::ready(());
        }
        let generation = self.rt.generation;
        // L'appel ne part qu'après la garde : un fichier déjà lu n'est pas redemandé au harness.
        let read = read(&Self::client(cx));
        apply(self, None);
        self.changed(cx);
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| {
                if generation == s.rt.generation {
                    apply(s, Some(result));
                    s.changed(cx);
                }
            });
        })
    }

    /// Lit la politique de relais de quota (une fois, sauf `force`).
    pub fn load_fallbacks(&mut self, force: bool, cx: &mut Context<Self>) -> Task<()> {
        if self.is_bash() {
            return Task::ready(());
        }
        self.load_module(ModuleKey::Fallbacks, force, |c| c.quota_fallbacks(), |s, r| loaded(&mut s.fallbacks, r), cx)
    }

    /// Lit les identités de secrets (une fois, sauf `force`).
    pub fn load_secrets(&mut self, force: bool, cx: &mut Context<Self>) -> Task<()> {
        if self.is_bash() && !self.harness_offers("harness_secret_identities") {
            return Task::ready(());
        }
        self.load_module(ModuleKey::Secrets, force, |c| c.secret_identities(), |s, r| loaded(&mut s.secrets, r), cx)
    }

    /// Lit les planifications (une fois, sauf `force`).
    pub fn load_schedules(&mut self, force: bool, cx: &mut Context<Self>) -> Task<()> {
        if self.is_bash() {
            return Task::ready(());
        }
        self.load_module(ModuleKey::Schedules, force, |c| c.schedules(), |s, r| loaded(&mut s.schedules, r), cx)
    }

    /// Remplace toute la politique ; `instance` : la source modifiée. `false` si refusée.
    pub fn save_fallbacks(&mut self, fallbacks: BTreeMap<String, Vec<String>>, instance: &str, cx: &mut Context<Self>) -> Task<bool> {
        if self.fallbacks.op.is_some() {
            return Task::ready(false);
        }
        let op = FallbacksOp { instance: instance.to_string() };
        self.fallbacks.op = Some(op.clone());
        self.fallbacks.action_error = None;
        let call = Self::client(cx).save_quota_fallbacks(QuotaFallbacksSave { fallbacks });
        self.act_on_module(call, None, move |s| &mut s.fallbacks, op, cx)
    }

    /// Remplace toutes les identités ; `name` : celle concernée (vide pour un ajout). `false` si refusé.
    pub fn save_secret_identities(&mut self, identities: Vec<SecretIdentityEntry>, name: &str, cx: &mut Context<Self>) -> Task<bool> {
        let call = Self::client(cx).save_secret_identities(SecretIdentitiesSave { identities });
        self.act_on_secrets(SecretsOp { kind: SecretsOpKind::Save, name: name.to_string() }, None, call, cx)
    }

    /// Envoie la valeur d'une identité au coffre ; elle ne fait que traverser (ni état, ni erreur).
    pub fn set_secret_value(&mut self, name: &str, value: String, cx: &mut Context<Self>) -> Task<bool> {
        let call = Self::client(cx).set_secret_value(SecretValueSet { name: name.to_string(), value: value.clone() });
        self.act_on_secrets(SecretsOp { kind: SecretsOpKind::Set, name: name.to_string() }, Some(value), call, cx)
    }

    pub fn remove_secret_value(&mut self, name: &str, cx: &mut Context<Self>) -> Task<bool> {
        let call = Self::client(cx).remove_secret_value(SecretValueRemoveCall { name: name.to_string() });
        self.act_on_secrets(SecretsOp { kind: SecretsOpKind::Remove, name: name.to_string() }, None, call, cx)
    }

    fn act_on_secrets(
        &mut self,
        op: SecretsOp,
        secret: Option<String>,
        call: HarnessFuture<SecretIdentities>,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        if self.secrets.op.is_some() {
            return Task::ready(false);
        }
        self.secrets.op = Some(op.clone());
        self.secrets.action_error = None;
        self.act_on_module(call, secret, |s| &mut s.secrets, op, cx)
    }

    /// Remplace toutes les planifications ; `id` : celle concernée (vide pour un ajout). `false` si refusé.
    pub fn save_schedules(&mut self, schedules: Vec<ScheduleEntry>, id: &str, cx: &mut Context<Self>) -> Task<bool> {
        if self.schedules.op.is_some() {
            return Task::ready(false);
        }
        let op = SchedulesOp { id: id.to_string() };
        self.schedules.op = Some(op.clone());
        self.schedules.action_error = None;
        let call = Self::client(cx).save_schedules(SchedulesSave { schedules });
        self.act_on_module(call, None, |s| &mut s.schedules, op, cx)
    }

    /// Une action sur le fichier d'un module, une à la fois (l'opération est déjà posée) : la vue
    /// rendue par le harness remplace l'ancienne ; un refus est gardé tel quel, sans `secret`.
    fn act_on_module<V: 'static, Op: PartialEq + 'static>(
        &mut self,
        call: HarnessFuture<V>,
        secret: Option<String>,
        slot: fn(&mut Self) -> &mut ModuleSlot<V, Op>,
        op: Op,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let generation = self.rt.generation;
        self.changed(cx);
        cx.spawn(async move |this, cx| {
            let result = call.await;
            this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return false;
                }
                let m = slot(s);
                if m.op.as_ref() == Some(&op) {
                    m.op = None;
                }
                let ok = match result {
                    Ok(view) => {
                        m.view = Some(view);
                        m.error = None;
                        true
                    }
                    Err(e) => {
                        m.action_error = Some(scrub(&e, secret.as_deref()));
                        false
                    }
                };
                s.changed(cx);
                ok
            })
            .unwrap_or(false)
        })
    }

    pub fn dismiss_fallbacks_error(&mut self, cx: &mut Context<Self>) {
        self.fallbacks.action_error = None;
        self.changed(cx);
    }

    pub fn dismiss_secrets_error(&mut self, cx: &mut Context<Self>) {
        self.secrets.action_error = None;
        self.changed(cx);
    }

    pub fn dismiss_schedules_error(&mut self, cx: &mut Context<Self>) {
        self.schedules.action_error = None;
        self.changed(cx);
    }

    // ---------- usage ----------

    /// Lit l'usage d'un compte (`harness_account`) : une lecture à la fois par compte (une demande
    /// forcée pendant la lecture en relance une après elle) et par fournisseur, la vue précédente
    /// gardée pendant la relecture. Sans `force`, une lecture de moins d'une minute suffit. La
    /// lecture est celle des réglages du moteur ([`Self::load_setup`]) : aucune n'est doublée.
    pub fn load_usage(&mut self, target: UsageTarget, force: bool, cx: &mut Context<Self>) -> Task<()> {
        if self.is_bash() && !self.harness_offers("harness_account") {
            return Task::ready(());
        }
        let key = usage_key(&target);
        if let Some(running) = self.rt.usage_reads.get(&key) {
            if force {
                running.again.set(true);
            }
            // Rejointe (celle des réglages d'un moteur comprise) : qui attend les compteurs attend sa réponse.
            let task = running.task.clone();
            return cx.spawn(async move |_, _| {
                task.await;
            });
        }
        let at = self.usage.get(&key).and_then(|u| u.at);
        if !force && at.is_some_and(|at| crate::now_ms() - at < USAGE_TIMING.fresh) {
            return Task::ready(());
        }
        let task = self.start_account_read(target, cx).task;
        cx.spawn(async move |_, _| {
            task.await;
        })
    }

    /// Lance la lecture d'un compte (`harness_account`) et l'inscrit pour les compteurs et les
    /// réglages des moteurs. Elle part après celle en cours chez ce fournisseur (un autre compte) :
    /// jamais deux à la fois, celle de Claude lance un processus. La vue précédente est gardée
    /// pendant la lecture ; la réponse remplit le compteur du compte, et une relecture demandée
    /// pendant la lecture part juste après elle, avant que la réponse ne soit rendue.
    fn start_account_read(&mut self, target: UsageTarget, cx: &mut Context<Self>) -> AccountRead {
        let key = usage_key(&target);
        let generation = self.rt.generation;
        let ticket = self.rt.next_account_read;
        self.rt.next_account_read += 1;
        let again = Rc::new(Cell::new(false));
        self.usage.entry(key.clone()).or_default().loading = true;
        self.changed(cx);
        let provider = target.provider.clone();
        let previous = self.rt.usage_chains.get(&provider).map(|r| r.task.clone());
        let task = {
            let again = again.clone();
            let key = key.clone();
            cx.spawn(async move |this, cx| {
                if let Some(previous) = previous {
                    previous.await;
                }
                let call = target.call();
                let read = this.update(cx, |s, cx| (generation == s.rt.generation).then(|| Self::client(cx).account(call))).ok()?;
                let result = match read {
                    Some(read) => Some(read.await),
                    None => None,
                };
                this.update(cx, |s, cx| {
                    // Seule la lecture inscrite se retire, même après un changement de connexion :
                    // une plus récente du même compte (connexion suivante) reste.
                    if s.rt.usage_reads.get(&key).is_some_and(|r| r.ticket == ticket) {
                        s.rt.usage_reads.remove(&key);
                        if let Some(slot) = s.usage.get_mut(&key) {
                            slot.loading = false;
                        }
                        s.changed(cx);
                    }
                    if s.rt.usage_chains.get(&target.provider).is_some_and(|r| r.ticket == ticket) {
                        s.rt.usage_chains.remove(&target.provider);
                    }
                    if generation != s.rt.generation {
                        return None;
                    }
                    let result = result?;
                    let slot = s.usage.entry(key.clone()).or_default();
                    match &result {
                        Ok(view) => {
                            slot.view = Some(view.clone());
                            slot.error = None;
                        }
                        // La dernière vue reste : le refus s'affiche à côté d'elle.
                        Err(e) => slot.error = Some(e.clone()),
                    }
                    slot.at = Some(crate::now_ms());
                    s.changed(cx);
                    if again.get() {
                        s.load_usage(target.clone(), true, cx).detach();
                    }
                    Some(result)
                })
                .ok()
                .flatten()
            })
            .shared()
        };
        let read = AccountRead { ticket, again, task };
        self.rt.usage_reads.insert(key, read.clone());
        self.rt.usage_chains.insert(provider, read.clone());
        read
    }

    /// Les compteurs (AC-1.3) : liste les comptes de chaque moteur à comptes, puis lit l'usage de
    /// chacun (sans `force`, une lecture fraîche suffit). Un moteur dont la liste est refusée n'a pas de compteur.
    pub fn load_meters(&mut self, force: bool, cx: &mut Context<Self>) -> Task<()> {
        if self.is_bash() && !self.harness_offers("harness_engine_accounts") {
            return Task::ready(());
        }
        let generation = self.rt.generation;
        let engines: Vec<EngineDescriptor> = self.settings_engines().iter().filter(|e| e.accounts && !e.is_api()).cloned().collect();
        cx.spawn(async move |this, cx| {
            for engine in &engines {
                if !Self::list_accounts(&this, &engine.id, generation, cx).await {
                    return;
                }
            }
            // Lectures en série par fournisseur (`load_usage`) : celle de Claude lance un processus.
            let Ok(reads) = this.update(cx, |s, cx| {
                meters_of(s.settings_engines(), &s.meter_accounts)
                    .into_iter()
                    .map(|m| s.load_usage(m.target, force, cx))
                    .collect::<Vec<_>>()
            }) else {
                return;
            };
            futures::future::join_all(reads).await;
            // Le harness ne reconnaît deux connexions au même abonnement (`duplicate_of`) qu'une fois
            // l'identité de chacune lue, par ces lectures : au premier démarrage, la liste d'avant
            // les proposait comme deux comptes.
            let several = this
                .update(cx, |s, _| engines.iter().map(|e| e.id.clone()).filter(|id| s.accounts_of(id).len() > 1).collect::<Vec<_>>())
                .unwrap_or_default();
            for engine in several {
                if !Self::list_accounts(&this, &engine, generation, cx).await {
                    return;
                }
            }
            let _ = this.update(cx, |s, cx| {
                if generation == s.rt.generation && !s.rt.meters_read {
                    s.rt.meters_read = true;
                    s.changed(cx);
                }
            });
        })
    }

    /// Relit les comptes d'un moteur ; `false` : la connexion a changé entre-temps, ne plus rien lire.
    async fn list_accounts(this: &WeakEntity<Self>, engine: &str, generation: u64, cx: &mut gpui_kit::AsyncApp) -> bool {
        let Ok(read) = this.update(cx, |_, cx| Self::client(cx).engine_accounts(EngineCall { engine: engine.to_string() })) else {
            return false;
        };
        let result = read.await;
        this.update(cx, |s, cx| {
            if generation != s.rt.generation {
                return false;
            }
            // Liste refusée : les réglages du moteur en diront la raison.
            if let Ok(accounts) = result {
                s.meter_accounts.insert(engine.to_string(), accounts);
                s.changed(cx);
            }
            true
        })
        .unwrap_or(false)
    }

    /// Change les préférences de la page Usage (revalidées, gardées dans le stockage).
    pub fn set_usage_prefs(&mut self, patch: impl FnOnce(&mut UsagePrefs), cx: &mut Context<Self>) {
        let mut next = self.usage_prefs.clone();
        patch(&mut next);
        let next = parse_usage_prefs(&serde_json::to_value(&next).unwrap_or(serde_json::Value::Null));
        if next == self.usage_prefs {
            return;
        }
        // Stockage indisponible : le choix vaut pour la session.
        let _ = persist::storage(cx).set_json(USAGE_PREFS_KEY, &next);
        self.usage_prefs = next;
        self.changed(cx);
    }

    /// Lit l'usage de la période choisie (`harness_usage_summary`) : une lecture à la fois, les
    /// derniers chiffres gardés pendant la relecture et après un refus. Sans `force`, une lecture
    /// de la même période de moins d'une minute suffit ; un harness qui ne connaît pas la méthode
    /// n'est pas relu.
    pub fn load_usage_summary(&mut self, force: bool, cx: &mut Context<Self>) -> Task<()> {
        if self.is_bash() && !self.harness_offers("harness_usage_summary") {
            return Task::ready(());
        }
        let period = self.usage_prefs.period;
        if let Some(read) = &self.rt.summary_read {
            // Une relecture demandée pendant la lecture part après elle.
            if force {
                read.set(true);
            }
            return Task::ready(());
        }
        let h = &self.usage_history;
        if !force && h.unsupported {
            return Task::ready(());
        }
        if !force
            && h.summary.is_some()
            && h.period == Some(period)
            && h.at.is_some_and(|at| crate::now_ms() - at < USAGE_TIMING.fresh)
        {
            return Task::ready(());
        }
        let generation = self.rt.generation;
        let again = Rc::new(Cell::new(false));
        self.rt.summary_read = Some(again.clone());
        self.usage_history.loading = true;
        self.changed(cx);
        let range = period_range(period, crate::now_ms(), &crate::zone::LocalZone);
        let call = Self::client(cx).usage_summary(UsageSummaryCall { since_ms: range.since_ms, until_ms: range.until_ms });
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this
                .update(cx, |s, cx| {
                    if generation != s.rt.generation {
                        return;
                    }
                    let h = &mut s.usage_history;
                    match result {
                        Ok(summary) => {
                            h.period = Some(period);
                            h.summary = Some(summary);
                            h.error = None;
                            h.unsupported = false;
                        }
                        // Les derniers chiffres restent : le refus s'affiche à côté d'eux (AC-4.2).
                        Err(e) if unknown_method(&e, "harness_usage_summary") => {
                            h.unsupported = true;
                            h.error = None;
                        }
                        Err(e) => h.error = Some(e),
                    }
                    h.at = Some(crate::now_ms());
                    h.loading = false;
                    s.rt.summary_read = None;
                    s.changed(cx);
                    // Période changée pendant la lecture : relue sans attendre.
                    if again.get() || s.usage_prefs.period != period {
                        s.load_usage_summary(true, cx).detach();
                    }
                });
        })
    }
}

/// Une lecture de module : `None` la commence, `Some` la finit.
fn loaded<V, Op>(slot: &mut ModuleSlot<V, Op>, result: Option<Result<V, String>>) {
    match result {
        None => slot.loading = true,
        Some(Ok(view)) => {
            slot.view = Some(view);
            slot.error = None;
            slot.loading = false;
        }
        Some(Err(e)) => {
            slot.error = Some(e);
            slot.loading = false;
        }
    }
}
