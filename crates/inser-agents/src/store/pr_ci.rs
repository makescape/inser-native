//! US12 · T064 · La surveillance des contrôles, partagée entre fenêtres.
//!
//! Un seul suivi par profil, PR et compte ([`CiTarget::key`]), tant qu'au moins une vue le
//! demande : chaque vue garde un [`CiFollow`] ; le dernier lâché (ou détruit avec sa fiche),
//! aucune nouvelle lecture ne part. Une lecture à la fois par suivi ; la suivante attend le
//! délai de [`CiHistory::next_delay_ms`] (état des contrôles, échecs, quota et `Retry-After`
//! de la forge). Une réponse plus ancienne que l'état connu est ignorée par l'historique.
//!
//! Tout terminé, la relecture entière s'espace. D'ici là, seule la tête est relue, une requête
//! toutes les [`HEAD_MS`] : un nouveau commit relance aussitôt une lecture entière, une PR fermée
//! n'en demande plus.
//!
//! Les lectures et les attentes passent par un [`CiDriver`] : `gh` sur le runtime de Core dans
//! l'application, un double dans les tests. Rien ici ne lance de commande ni ne publie ; les
//! alertes restent internes ([`CiHistory::alerts`]), sans notification système.

use std::collections::HashMap;
use std::rc::{Rc, Weak};

use gpui_kit::{App, Context, Task};
use inser_core::session_panel::pr_ci::{CiHistory, CiOutcome, CiReading, CiStatus, CiTarget, HEAD_MS, HeadProbe, Tested};

use super::{AgentsStore, PrHeadChange, PrHeadRead};

/// Suivis arrêtés gardés pour leur dernier état (date et motif lisibles après l'arrêt).
const MAX_STOPPED: usize = 16;

/// Lance une lecture des contrôles et les attentes entre deux lectures.
pub trait CiDriver: 'static {
    fn read(&self, target: CiTarget, seq: u64, now_ms: i64, cx: &mut App) -> Task<CiReading>;
    fn wait(&self, ms: u64, cx: &mut App) -> Task<()>;
    /// Ce lecteur sait relire la tête seule ([`Self::read_head`]).
    fn reads_head(&self) -> bool {
        false
    }
    /// Relit la tête seule, sans les contrôles ; `None` : la relecture entière part.
    fn read_head(&self, _target: CiTarget, _now_ms: i64, _cx: &mut App) -> Option<Task<HeadProbe>> {
        None
    }
    fn now_ms(&self) -> i64 {
        crate::now_ms()
    }
}

/// Le suivi demandé par une vue. Le lâcher (ou le détruire) arrête les lectures quand plus
/// aucune vue ne le garde.
pub struct CiFollow {
    key: String,
    target: CiTarget,
    alive: Rc<Option<PrHeadRead>>,
}

impl CiFollow {
    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn target(&self) -> &CiTarget {
        &self.target
    }
}

impl std::fmt::Debug for CiFollow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CiFollow").field("key", &self.key).finish()
    }
}

/// Les destinataires à la prise de lecture ou à leur arrivée en cours de route.
/// Une fiche fermée ne retient pas le suivi. Un arrêt explicite retire son destinataire.
struct CiRead {
    seq: u64,
    heads: Vec<CiSignal>,
    epoch: u64,
    sessions: Vec<(Weak<Option<PrHeadRead>>, PrHeadRead)>,
}

/// La réponse concerne les intentions déjà présentes, même si leur fiche
/// rejoint le suivi plus tard. Rien ici ne maintient une intention en vie.
struct CiSignal {
    head: String,
    checks: Vec<(PrHeadRead, Weak<std::cell::OnceCell<PrHeadChange>>)>,
}

impl CiSignal {
    fn capture(store: &AgentsStore, target: &CiTarget, head: &str) -> Self {
        let checks = store.rt.pr_head_checks.iter().filter(|check| {
            let key = &check.key;
            key.profile == check.scope.profile && key.pr.same(&target.pr)
                && key.account.eq_ignore_ascii_case(&target.account) && !key.head_sha.eq_ignore_ascii_case(head)
                && check.scope.current(store) && store.session_connected(&key.task_id)
                && check.refusal.strong_count() > 0
        }).map(|check| (check.scope.clone(), check.refusal.clone())).collect();
        Self { head: head.into(), checks }
    }

    fn deliver(&self, store: &AgentsStore, session: &PrHeadRead) {
        if !session.current(store) || !store.session_connected(&session.task_id) { return; }
        for (scope, check) in &self.checks {
            if scope == session && let Some(refusal) = check.upgrade() {
                refusal.get_or_init(|| PrHeadChange::Moved);
            }
        }
    }
}

struct CiWatch {
    target: CiTarget,
    history: CiHistory,
    followers: Vec<Weak<Option<PrHeadRead>>>,
    driver: Option<Rc<dyn CiDriver>>,
    /// Boucle en cours ; une boucle d'une génération dépassée s'arrête d'elle-même.
    generation: u64,
    running: bool,
    reading: Option<CiRead>,
    reads: u64,
    /// La prochaine relecture entière, si la tête est relue seule d'ici là.
    full_at_ms: Option<i64>,
    /// La PR était ouverte à la dernière relecture de sa tête.
    open: bool,
    touched_ms: i64,
    _task: Option<Task<()>>,
}

impl CiWatch {
    fn alive(&mut self) -> bool {
        self.followers.retain(|f| f.strong_count() > 0);
        !self.followers.is_empty()
    }
}

/// Les suivis du store.
#[derive(Default)]
pub(super) struct CiWatches {
    map: HashMap<String, CiWatch>,
    next_seq: u64,
    next_generation: u64,
}

/// Après une lecture entière en échec, la tête seule dit vite si la PR est encore ouverte.
const AFTER_FAILURE_MS: u64 = 2_000;

/// Le prochain pas d'une boucle de suivi.
// Valeur de passage, une par tour de la boucle de suivi : la taille de `Task<CiReading>` n'y coûte rien.
#[allow(clippy::large_enum_variant)]
enum Step {
    Read(Task<CiReading>, u64),
    Head(Task<HeadProbe>),
    Wait(Task<()>),
}

impl AgentsStore {
    /// La clé d'un suivi : profil, PR et compte.
    pub fn ci_key(&self, target: &CiTarget) -> String {
        format!("{}|{}", self.draft_profile(), target.key())
    }

    /// Une vue demande le suivi de `target` ; il est partagé avec les autres vues du même profil,
    /// de la même PR et du même compte.
    pub fn follow_ci(
        &mut self,
        target: CiTarget,
        driver: Rc<dyn CiDriver>,
        cx: &mut Context<Self>,
    ) -> CiFollow {
        self.follow_ci_for(None, target, driver, cx)
    }

    /// Rattache les observations du suivi à la session qui les demande.
    pub fn follow_ci_for(
        &mut self,
        task_id: Option<&str>,
        target: CiTarget,
        driver: Rc<dyn CiDriver>,
        cx: &mut Context<Self>,
    ) -> CiFollow {
        let key = self.ci_key(&target);
        let alive = Rc::new(task_id.map(|task_id| self.pr_head_read(task_id)));
        let now = driver.now_ms();
        // La lecture partagée peut avoir déjà livré B et rester bloquée ensuite.
        if let Some(session) = alive.as_ref()
            && let Some(read) = self.rt.ci.map.get(&key).and_then(|w| w.reading.as_ref())
            && read.epoch == self.epoch
        {
            for signal in &read.heads {
                signal.deliver(self, session);
            }
        }
        let watch = self
            .rt
            .ci
            .map
            .entry(key.clone())
            .or_insert_with(|| CiWatch {
                target: target.clone(),
                history: CiHistory::new(target.clone()),
                followers: Vec::new(),
                driver: None,
                generation: 0,
                running: false,
                reading: None,
                reads: 0,
                full_at_ms: None,
                open: true,
                touched_ms: now,
                _task: None,
            });
        if let Some(read) = &mut watch.reading && let Some(session) = alive.as_ref() {
            read.sessions.push((Rc::downgrade(&alive), session.clone()));
        }
        watch.followers.push(Rc::downgrade(&alive));
        watch.target = target.clone();
        watch.touched_ms = now;
        if !watch.running {
            if matches!(watch.history.status, CiStatus::AccountChanged(_)) {
                watch.history = CiHistory::new(target.clone());
            }
            watch.driver = Some(driver);
            self.start_ci(&key, cx);
        }
        cx.notify();
        CiFollow {
            key,
            target,
            alive,
        }
    }

    /// La vue lâche son suivi ; sans autre vue, la boucle s'arrête tout de suite.
    pub fn unfollow_ci(&mut self, follow: CiFollow, cx: &mut Context<Self>) {
        let key = follow.key.clone();
        if let Some(read) = self.rt.ci.map.get_mut(&key).and_then(|w| w.reading.as_mut()) {
            let removed = Rc::downgrade(&follow.alive);
            read.sessions.retain(|(f, _)| !f.ptr_eq(&removed));
        }
        drop(follow);
        if let Some(watch) = self.rt.ci.map.get_mut(&key)
            && !watch.alive()
        {
            Self::stop_watch(watch);
        }
        self.evict_ci();
        cx.notify();
    }

    fn stop_watch(watch: &mut CiWatch) {
        watch.running = false;
        watch.reading = None;
        watch.generation = watch.generation.wrapping_add(1);
        // La boucle (et une lecture en vol) est abandonnée : sa réponse n'est jamais appliquée.
        watch._task = None;
    }

    /// Les suivis arrêtés les plus anciens partent au-delà de `MAX_STOPPED`.
    fn evict_ci(&mut self) {
        let mut stopped: Vec<(i64, String)> = self
            .rt
            .ci
            .map
            .iter()
            .filter(|(_, w)| !w.running)
            .map(|(k, w)| (w.touched_ms, k.clone()))
            .collect();
        if stopped.len() <= MAX_STOPPED {
            return;
        }
        stopped.sort();
        for (_, key) in stopped.iter().take(stopped.len() - MAX_STOPPED) {
            self.rt.ci.map.remove(key);
        }
    }

    /// L'historique d'un suivi, même arrêté.
    pub fn ci_history(&self, key: &str) -> Option<&CiHistory> {
        self.rt.ci.map.get(key).map(|w| &w.history)
    }

    /// Des lectures périodiques partent pour ce suivi.
    pub fn ci_watching(&self, key: &str) -> bool {
        self.rt
            .ci
            .map
            .get(key)
            .is_some_and(|w| w.running && w.followers.iter().any(|f| f.strong_count() > 0))
    }

    /// Une lecture est en vol.
    pub fn ci_reading(&self, key: &str) -> bool {
        self.rt.ci.map.get(key).is_some_and(|w| w.reading.is_some())
    }

    /// La dernière relecture de la tête a trouvé la PR fermée ou fusionnée.
    pub fn ci_closed(&self, key: &str) -> bool {
        self.rt.ci.map.get(key).is_some_and(|w| !w.open)
    }

    /// Lectures parties pour ce suivi depuis sa création.
    pub fn ci_reads(&self, key: &str) -> u64 {
        self.rt.ci.map.get(key).map_or(0, |w| w.reads)
    }

    /// « Actualiser » : relit tout de suite, sauf lecture en vol, quota ou attente de la forge.
    pub fn refresh_ci(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(watch) = self.rt.ci.map.get_mut(key) else {
            return false;
        };
        let now = watch
            .driver
            .as_ref()
            .map_or_else(crate::now_ms, |d| d.now_ms());
        if !watch.running || watch.reading.is_some() || !watch.alive() || !watch.history.can_read(now) {
            return false;
        }
        self.start_ci(key, cx);
        true
    }

    fn start_ci(&mut self, key: &str, cx: &mut Context<Self>) {
        self.rt.ci.next_generation += 1;
        let generation = self.rt.ci.next_generation;
        let Some(watch) = self.rt.ci.map.get_mut(key) else {
            return;
        };
        watch.generation = generation;
        watch.running = true;
        watch.reading = None;
        watch.full_at_ms = None;
        let key = key.to_string();
        watch._task = Some(cx.spawn(async move |this, cx| {
            loop {
                let step = match this.update(cx, |s, cx| s.ci_step(&key, generation, cx)) {
                    Ok(Some(step)) => step,
                    _ => return,
                };
                let wait = match step {
                    Step::Wait(wait) => wait,
                    Step::Head(read) => {
                        let probe = read.await;
                        match this.update(cx, |s, cx| s.ci_probed(&key, generation, probe, cx)) {
                            Ok(Some(Some(wait))) => wait,
                            // La tête a bougé : la lecture entière part tout de suite.
                            Ok(Some(None)) => continue,
                            _ => return,
                        }
                    }
                    Step::Read(read, seq) => {
                        let reading = read.await;
                        match this.update(cx, |s, cx| s.ci_finish(&key, generation, seq, reading, cx)) {
                            Ok(Some(wait)) => wait,
                            _ => return,
                        }
                    }
                };
                wait.await;
            }
        }));
    }

    /// Le pas suivant : arrêter sans abonné, attendre la forge, ou lire.
    fn ci_step(&mut self, key: &str, generation: u64, cx: &mut Context<Self>) -> Option<Step> {
        self.rt.ci.next_seq += 1;
        let seq = self.rt.ci.next_seq;
        let active = self
            .rt
            .ci
            .map
            .get(key)
            .is_some_and(|watch| self.ci_key(&watch.target) == key);
        let watch = self.rt.ci.map.get_mut(key)?;
        if watch.generation != generation || !watch.running {
            return None;
        }
        if !active || !watch.alive() {
            // La dernière vue a disparu sans lâcher son suivi : aucune lecture ne part.
            watch.running = false;
            watch.generation = watch.generation.wrapping_add(1);
            cx.notify();
            return None;
        }
        let driver = watch.driver.clone()?;
        let now = driver.now_ms();
        if !watch.history.can_read(now) {
            let Some(delay) = watch.history.next_delay_ms(now) else {
                watch.running = false;
                cx.notify();
                return None;
            };
            return Some(Step::Wait(driver.wait(delay.max(1), cx)));
        }
        if (!watch.open || watch.full_at_ms.is_some_and(|at| now < at))
            && let Some(read) = driver.read_head(watch.target.clone(), now, cx)
        {
            return Some(Step::Head(read));
        }
        watch.full_at_ms = None;
        watch.reads += 1;
        watch.touched_ms = now;
        // « Garder cette liaison » conserve le suivi. Chaque lecture prend la
        // génération du moment, sans prolonger la vie des abonnements.
        let sessions = watch.followers.iter().filter_map(|f| {
            let mut session = f.upgrade()?.as_ref().clone()?;
            session.revision = self.rt.pr_bindings.get(&(session.profile.clone(), session.task_id.clone())).map_or(0, |b| b.revision);
            Some((f.clone(), session))
        }).collect();
        watch.reading = Some(CiRead { seq, heads: Vec::new(), epoch: self.epoch, sessions });
        let target = watch.target.clone();
        let read = driver.read(target, seq, now, cx);
        cx.notify();
        Some(Step::Read(read, seq))
    }

    /// Chaque réponse appartient à une seule lecture du suivi. Le quota et
    /// l’historique attendent toujours son résultat complet.
    pub fn observe_ci_head(&mut self, target: &CiTarget, seq: u64, head: &str) {
        let key = self.ci_key(target);
        let Some(read) = self.rt.ci.map.get(&key).and_then(|w| w.reading.as_ref()) else { return };
        if read.seq != seq || read.epoch != self.epoch { return; }
        let signal = CiSignal::capture(self, target, head);
        for (_, session) in &read.sessions {
            signal.deliver(self, session);
        }
        if let Some(read) = self.rt.ci.map.get_mut(&key).and_then(|w| w.reading.as_mut()) {
            read.heads.push(signal);
        }
    }

    /// La tête relue seule : inchangée, l'attente suivante ; changée, rien à attendre. PR refermée :
    /// il n'y a plus de contrôles à lire, seule sa réouverture en relance la lecture. `None` : le
    /// suivi s'arrête.
    fn ci_probed(&mut self, key: &str, generation: u64, probe: HeadProbe, cx: &mut Context<Self>) -> Option<Option<Task<()>>> {
        let watch = self.rt.ci.map.get_mut(key)?;
        if watch.generation != generation || !watch.running {
            return None;
        }
        watch.history.not_before_ms = watch.history.not_before_ms.max(probe.not_before_ms);
        let was_open = watch.open;
        if probe.head.is_some() {
            watch.open = probe.open;
        }
        let driver = watch.driver.clone()?;
        if !watch.open {
            if was_open {
                cx.notify();
            }
            return Some(Some(driver.wait(HEAD_MS, cx)));
        }
        let moved = !was_open || probe.head.as_deref().is_some_and(|head| watch.history.head.as_deref() != Some(head));
        let left = watch.full_at_ms.map_or(0, |at| (at - driver.now_ms()).max(0) as u64);
        if moved || left == 0 {
            watch.full_at_ms = None;
            return Some(None);
        }
        Some(Some(driver.wait(left.min(HEAD_MS), cx)))
    }

    /// Range la lecture et rend l'attente avant la suivante ; `None` : le suivi s'arrête.
    fn ci_finish(
        &mut self,
        key: &str,
        generation: u64,
        seq: u64,
        reading: CiReading,
        cx: &mut Context<Self>,
    ) -> Option<Task<()>> {
        let active = self.ci_key(&reading.target) == key;
        let watch = self.rt.ci.map.get_mut(key)?;
        if watch.generation != generation || !watch.running {
            return None;
        }
        let read = watch.reading.take()?;
        // Le quota appartient à la clé du suivi, même après reconnexion.
        // L’époque reste obligatoire pour toute observation de révision.
        if reading.seq == seq && reading.target.key() == watch.target.key() {
            watch.history.not_before_ms = watch.history.not_before_ms.max(reading.not_before_ms);
        }
        // La dernière fiche peut avoir disparu pendant la lecture. Seule
        // l’admission en cours en tient compte, jamais l’historique abandonné.
        if active && read.epoch == self.epoch && reading.seq == seq {
            for (_, session) in read.sessions {
                if let CiOutcome::AccountChanged(_) = &reading.outcome {
                    session.account_changed(self, &reading.target.pr, &reading.target.account,
                        &reading.target.pr.kind().words(inser_core::i18n::tr("GitHub account changed", "Le compte GitHub a changé")));
                }
                let CiOutcome::Observed(observed) = &reading.outcome else { continue };
                // Les abonnés, même tardifs, ont déjà reçu les têtes diffusées.
                // Ne pas les rejouer sur une préparation postérieure.
                for rev in &observed.revisions {
                    if rev.tested == Tested::Head && !read.heads.iter().any(|s| s.head == rev.sha) {
                        session.observe(self, &reading.target.pr, &reading.target.account, &rev.sha);
                    }
                }
                if !read.heads.iter().any(|s| s.head == observed.head) {
                    session.observe(self, &reading.target.pr, &reading.target.account, &observed.head);
                }
            }
        }
        let watch = self.rt.ci.map.get_mut(key)?;
        if !active || !watch.alive() {
            watch.running = false;
            cx.notify();
            return None;
        }
        if read.epoch == self.epoch && reading.seq == seq {
            watch.history.apply(&reading);
        }
        cx.notify();
        let driver = watch.driver.clone()?;
        let now = driver.now_ms();
        match watch.history.next_delay_ms(now) {
            // La tête se relit seule jusqu'à la prochaine relecture entière : chaque minute quand
            // tout est terminé, tout de suite après un échec, qui peut venir d'une PR refermée.
            Some(delay) if matches!(watch.history.status, CiStatus::Fresh | CiStatus::Unavailable(_)) && delay > HEAD_MS && driver.reads_head() => {
                watch.full_at_ms = Some(now.saturating_add_unsigned(delay));
                let first = if watch.history.status == CiStatus::Fresh { HEAD_MS } else { AFTER_FAILURE_MS };
                Some(driver.wait(first, cx))
            }
            Some(delay) => Some(driver.wait(delay.max(1), cx)),
            None => {
                watch.running = false;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests;
