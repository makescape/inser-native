//! Port de `settings/useUsageActivity.ts` — lectures de l'activité de la page « Forfait et
//! usage » : le journal du harness (`harness_activity`, 53 semaines) et, seulement sur demande de
//! l'utilisateur, les historiques locaux de Codex et de Claude Code (`local_activity`). Une lecture
//! à la fois de chaque ; les derniers chiffres restent pendant une relecture et après un refus.
//!
//! Entité globale : `UsageActivityStore::global(cx)` ; actions `load_journal`, `load_local`,
//! `drop_local` ; événement [`UsageActivityEvent::Changed`] (et `notify`).

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global, Task};

use crate::harness::{ActivityCall, LocalActivity, LocalActivityCall, LocalProvider, ProviderActivity, harness_client, unknown_method};
use crate::usage::USAGE_TIMING;
use crate::usage_activity::{activity_since, from_local, local_utc_offset_minutes};
use crate::zone::LocalZone;

/// Une lecture : les données, le dernier refus, et l'heure de la dernière réponse.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ActivityRead {
    /// Par fournisseur ; `None` tant que rien n'est lu.
    pub data: Option<Vec<ProviderActivity>>,
    pub error: Option<String>,
    pub loading: bool,
    pub at: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct JournalActivity {
    pub read: ActivityRead,
    /// Le harness répond « méthode inconnue : harness_activity ».
    pub unsupported: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LocalActivityRead {
    pub read: ActivityRead,
    /// Quarts d'heure pour le détail de la période, partagés entre les deux vues.
    pub providers: Rc<[LocalProvider]>,
    /// Ce que la lecture n'a pas pu compter (source écartée en entier).
    pub warnings: Vec<String>,
}

impl LocalActivityRead {
    fn finish(&mut self, result: Result<LocalActivity, String>) {
        match result {
            Ok(report) => {
                self.read.data = Some(from_local(&report.providers, &LocalZone));
                self.providers = report.providers.into();
                self.warnings = report.warnings;
                self.read.error = None;
            }
            Err(e) => self.read.error = Some(e),
        }
        self.read.at = Some(crate::now_ms());
        self.read.loading = false;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageActivityEvent {
    Changed,
}

struct LocalRun {
    again: Cell<bool>,
    dropped: Cell<bool>,
}

#[derive(Default)]
pub struct UsageActivityStore {
    pub journal: JournalActivity,
    pub bash: LocalActivityRead,
    pub local: LocalActivityRead,
    journal_run: Option<Rc<Cell<bool>>>,
    local_run: Option<Rc<LocalRun>>,
}

impl EventEmitter<UsageActivityEvent> for UsageActivityStore {}

struct UsageActivityGlobal(Entity<UsageActivityStore>);
impl Global for UsageActivityGlobal {}

impl UsageActivityStore {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<UsageActivityGlobal>() {
            return g.0.clone();
        }
        let e = cx.new(|_| Self::default());
        cx.set_global(UsageActivityGlobal(e.clone()));
        e
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(UsageActivityEvent::Changed);
        cx.notify();
    }

    /// Relit le journal (sans `force` : une lecture de moins d'une minute suffit, et un harness
    /// sans `harness_activity` n'est pas relu). Une demande forcée pendant la lecture relit après elle.
    pub fn load_journal(&mut self, force: bool, cx: &mut Context<Self>) -> Task<()> {
        if let Some(again) = &self.journal_run {
            if force {
                again.set(true);
            }
            return Task::ready(());
        }
        let j = &self.journal;
        let now = crate::now_ms();
        if !force && (j.unsupported || j.read.at.is_some_and(|at| now - at < USAGE_TIMING.fresh)) {
            return Task::ready(());
        }
        let again = Rc::new(Cell::new(false));
        self.journal_run = Some(again.clone());
        self.journal.read.loading = true;
        self.bash.read.loading = true;
        self.changed(cx);
        let call = harness_client(cx).activity(ActivityCall { since_ms: activity_since(now), utc_offset_minutes: local_utc_offset_minutes(now) });
        let bash = harness_client(cx).bash_activity(LocalActivityCall { since_ms: activity_since(now), until_ms: now });
        cx.spawn(async move |this, cx| {
            let (result, bash) = futures::join!(call, bash);
            let next = this
                .update(cx, |s, cx| {
                    s.bash.finish(bash);
                    let j = &mut s.journal;
                    match result {
                        Ok(data) => {
                            j.read.data = Some(data);
                            j.read.error = None;
                            j.unsupported = false;
                        }
                        Err(e) if unknown_method(&e, "harness_activity") => {
                            j.unsupported = true;
                            j.read.error = None;
                        }
                        Err(e) => j.read.error = Some(e),
                    }
                    j.read.at = Some(crate::now_ms());
                    j.read.loading = false;
                    s.journal_run = None;
                    s.changed(cx);
                    again.get().then(|| s.load_journal(true, cx))
                })
                .ok()
                .flatten();
            if let Some(next) = next {
                next.await;
            }
        })
    }

    /// Lit les historiques locaux : à n'appeler que sur demande de l'utilisateur.
    pub fn load_local(&mut self, force: bool, cx: &mut Context<Self>) -> Task<()> {
        if let Some(run) = &self.local_run {
            if force {
                run.again.set(true);
            }
            return Task::ready(());
        }
        let now = crate::now_ms();
        if !force && self.local.read.at.is_some_and(|at| now - at < USAGE_TIMING.fresh) {
            return Task::ready(());
        }
        let run = Rc::new(LocalRun { again: Cell::new(false), dropped: Cell::new(false) });
        self.local_run = Some(run.clone());
        self.local.read.loading = true;
        self.changed(cx);
        let call = harness_client(cx).local_activity(LocalActivityCall { since_ms: activity_since(now), until_ms: now });
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let next = this
                .update(cx, |s, cx| {
                    if s.local_run.as_ref().is_some_and(|r| Rc::ptr_eq(r, &run)) {
                        s.local_run = None;
                    }
                    if run.dropped.get() {
                        return None;
                    }
                    s.local.finish(result);
                    s.changed(cx);
                    run.again.get().then(|| s.load_local(true, cx))
                })
                .ok()
                .flatten();
            if let Some(next) = next {
                next.await;
            }
        })
    }

    /// Oublie les historiques locaux (l'utilisateur a retiré son accord) ; une lecture en cours est ignorée.
    pub fn drop_local(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = self.local_run.take() {
            run.dropped.set(true);
        }
        self.local = LocalActivityRead::default();
        self.changed(cx);
    }
}
