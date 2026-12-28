//! US36 · Éléments à traiter : demandes, échecs, relectures et tâches dues, sous une même clé
//! pour le Board, la palette, toutes les fenêtres et les avis système.
//!
//! - Identité : [`AttentionKey`] (profil, hôte, nature, fil, demande, révision). Une même source
//!   annoncée deux fois, ou lue depuis deux fenêtres, donne une seule entrée.
//! - Sources : le store du mode Agents (cartes, questions, échecs, changements à relire) et
//!   [`BacklogStore::agenda`] (échéances, délégations à vérifier). Une décision reste détenue par
//!   sa source : l'attention ne répond jamais, elle ouvre l'élément courant.
//! - État séparé par profil (`inser.agents.attention.v1.<profil>`) : lu, reporté, dernier avis.
//!   Chaque écriture prend le verrou de la clé ([`Storage::guard`]), relit le fichier
//!   ([`read_attention`]) puis l'écrit durablement : deux fenêtres ou deux processus ne
//!   s'écrasent pas et une occurrence n'est avisée qu'une fois. Un fichier illisible reste
//!   intact, en lecture seule, et rien n'est avisé.
//! - Horloge, zone et transport d'avis sont injectables. Le transport par défaut est inerte
//!   ([`InertNotifier`]) : `inser-app` pose le transport natif ([`set_system_notifier`]) et rend
//!   l'activation d'un avis par [`activate_alert`]. Le réveil du système appelle
//!   [`AttentionStore::wake`] ; sans lui, une vérification revient au plus tard chaque minute.

use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::{App, AppContext as _, Context, Entity, EntityId, EventEmitter, Global, Subscription, Task};
use inser_core::i18n::tr;

pub mod model;
pub mod notify;
#[cfg(test)]
mod tests;

pub use model::*;
pub use notify::*;

use crate::backlog::{AgendaItem, BacklogStore, Due};
use crate::persist::Storage;
use crate::store::{AgentsStore, HarnessLink};
use crate::toasts::{ToastAction, ToastOptions, Tone, toast};
use crate::zone::{LocalZone, Zone};

/// L'horloge murale en ms UTC (injectée par les tests et la recette).
pub type Clock = Rc<dyn Fn() -> i64>;

/// Délai maximal entre deux vérifications : une minuterie peut s'arrêter pendant la veille.
pub const WAKE_CHECK_MS: i64 = 60_000;
/// Deux activations de la même alerte dans ce délai n'ouvrent qu'une fois.
pub const DOUBLE_ACTIVATION_MS: i64 = 2_000;
/// Un état sans source depuis ce délai est oublié à la prochaine écriture.
const FORGET_MS: i64 = 24 * 3_600_000;

/// Ce qu'a produit l'activation d'une alerte (avis système, rappel, ligne du Board ou de la palette).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Activation {
    /// Le fil et sa demande courante sont ouverts (sans y répondre).
    Opened { key: String, session: String },
    /// Une tâche sans fil : le Board s'ouvre sur « À traiter ».
    Board { key: String },
    /// Déjà traitée ailleurs : le Board dit la décision actuelle.
    Resolved { key: String },
    /// La même alerte vient d'être ouverte.
    AlreadyOpen,
    /// Une alerte d'un autre profil : rien n'est ouvert.
    OtherProfile,
    /// L’état courant est inconnu, aucune décision ouverte.
    Disconnected,
    /// Une clé illisible.
    Invalid,
}

/// Ce que l'attention annonce à ses vues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttentionEvent {
    /// Une occurrence vient d'être avisée (système ou dans l'application), une seule fois.
    Delivered { key: String, via: Delivery },
}

fn no_profile() -> String {
    tr("No profile is connected yet", "Aucun profil n’est encore connecté").into()
}

fn gone() -> String {
    tr(
        "This item no longer needs attention",
        "Cet élément n’est plus à traiter",
    )
    .into()
}

fn past() -> String {
    tr("Choose a time in the future", "Choisis un moment à venir").into()
}

/// L'attention du profil connecté, partagée par toutes les fenêtres.
pub struct AttentionStore {
    agents: Entity<AgentsStore>,
    backlog: Option<(EntityId, Entity<BacklogStore>)>,
    profile: Option<String>,
    host: String,
    /// Le lien est prêt : les demandes de l'hôte sont complètes.
    ready: bool,
    file: Result<AttentionFile, String>,
    sources: Vec<Source>,
    agenda: Vec<AgendaItem>,
    items: Vec<AttentionItem>,
    filter: bool,
    notice: Option<String>,
    last_open: Option<(String, i64)>,
    /// Avis système retirés pendant cette exécution.
    withdrawn: HashSet<String>,
    notifier: Rc<dyn SystemNotifier>,
    permission: Option<NotifyPermission>,
    permission_check: Option<Task<()>>,
    check_at: Option<i64>,
    notification_epoch: u64,
    clock: Clock,
    zone: Rc<dyn Zone>,
    timer: Option<Task<()>>,
    _agents: Subscription,
    _backlog: Option<Subscription>,
}

struct AttentionGlobal(Entity<AttentionStore>);

impl Global for AttentionGlobal {}

impl EventEmitter<AttentionEvent> for AttentionStore {}

impl AttentionStore {
    /// Suit le store du mode Agents et le backlog, même sans Board ouvert.
    pub fn new(agents: &Entity<AgentsStore>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(agents, |this, _, cx| this.refresh(cx));
        Self {
            agents: agents.clone(),
            backlog: None,
            profile: None,
            host: LOCAL_HOST.into(),
            ready: false,
            file: Ok(AttentionFile::default()),
            sources: Vec::new(),
            agenda: Vec::new(),
            items: Vec::new(),
            filter: false,
            notice: None,
            last_open: None,
            withdrawn: HashSet::new(),
            notifier: Rc::new(InertNotifier),
            permission: None,
            permission_check: None,
            check_at: None,
            notification_epoch: 0,
            clock: Rc::new(crate::now_ms),
            zone: Rc::new(LocalZone),
            timer: None,
            _agents: observe,
            _backlog: None,
        }
    }

    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<AttentionGlobal>() {
            return g.0.clone();
        }
        let agents = AgentsStore::global(cx);
        let entity = cx.new(|cx| Self::new(&agents, cx));
        cx.set_global(AttentionGlobal(entity.clone()));
        entity.update(cx, |s, cx| s.refresh(cx));
        entity
    }

    pub fn try_global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<AttentionGlobal>().map(|g| g.0.clone())
    }

    /// Remplace l'état partagé (tests : une relance d'inser).
    pub fn set_global(cx: &mut App, entity: Entity<Self>) {
        cx.set_global(AttentionGlobal(entity));
    }

    pub fn set_clock(&mut self, clock: Clock, cx: &mut Context<Self>) {
        self.clock = clock;
        self.refresh(cx);
    }

    pub fn set_notifier(&mut self, notifier: Rc<dyn SystemNotifier>, cx: &mut Context<Self>) {
        self.invalidate_notifications();
        self.notifier = notifier;
        self.withdrawn.clear();
        self.check_permission(false, cx);
        cx.notify();
    }

    /// La zone des reports proposés. Un changement de fuseau ne déplace aucun instant gardé.
    pub fn set_zone(&mut self, zone: Rc<dyn Zone>) {
        self.zone = zone;
    }

    pub fn now(&self) -> i64 {
        (self.clock)()
    }

    pub fn profile(&self) -> Option<&str> {
        self.profile.as_deref()
    }

    /// Les rappels gardés sont illisibles : lecture seule.
    pub fn error(&self) -> Option<&str> {
        self.file.as_ref().err().map(String::as_str)
    }

    /// Tous les éléments, reportés compris, du plus urgent au moins urgent.
    pub fn items(&self) -> &[AttentionItem] {
        &self.items
    }

    pub fn item(&self, id: &str) -> Option<&AttentionItem> {
        self.items.iter().find(|i| i.id == id)
    }

    /// La liste « À traiter » : les éléments non reportés et les décisions bloquantes.
    pub fn active(&self) -> impl Iterator<Item = &AttentionItem> {
        self.items.iter().filter(|i| i.active())
    }

    /// Les éléments reportés qui ne bloquent rien.
    pub fn snoozed(&self) -> impl Iterator<Item = &AttentionItem> {
        self.items.iter().filter(|i| !i.active())
    }

    /// Le badge partagé.
    pub fn count(&self) -> usize {
        badge(&self.items)
    }

    pub fn settings(&self) -> AttentionSettings {
        self.file.as_ref().map(|f| f.settings.clone()).unwrap_or_default()
    }

    pub fn permission(&self) -> NotifyPermission {
        self.permission.unwrap_or_else(|| self.notifier.permission())
    }

    fn invalidate_notifications(&mut self) {
        self.notification_epoch = self.notification_epoch.wrapping_add(1);
        self.permission = None;
        self.permission_check = None;
        self.check_at = None;
    }

    fn check_permission(&mut self, user_enabled: bool, cx: &mut Context<Self>) -> bool {
        if !self.ready {
            return false;
        }
        if !user_enabled && self.permission_check.is_some() {
            return true;
        }
        let Some(check) = self.notifier.check(user_enabled, cx) else { return false };
        self.check_at = None;
        let epoch = self.notification_epoch;
        self.permission_check = Some(cx.spawn(async move |this, cx| {
            let permission = check.await;
            let _ = this.update(cx, |s, cx| {
                if s.notification_epoch == epoch {
                    s.permission_check = None;
                    // Rien n'a été réservé ni extrait avant la réponse. Relire le profil,
                    // les demandes encore ouvertes et les reports avant toute remise.
                    s.refresh_inner(Some(permission), cx);
                }
            });
        }));
        true
    }

    /// Le filtre « À traiter » du Board, partagé par toutes les fenêtres.
    pub fn filter(&self) -> bool {
        self.filter
    }

    pub fn set_filter(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.filter != on {
            self.filter = on;
            if !on {
                self.notice = None;
            }
            cx.notify();
        }
    }

    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub fn dismiss_notice(&mut self, cx: &mut Context<Self>) {
        if self.notice.take().is_some() {
            cx.notify();
        }
    }

    pub fn snooze_presets(&self) -> Vec<SnoozePreset> {
        snooze_presets(self.now(), self.zone.as_ref())
    }

    /// Le réveil du système ou la reprise de l'application : relire l'heure et rattraper les
    /// échéances manquées, une fois chacune.
    pub fn wake(&mut self, cx: &mut Context<Self>) {
        self.check_at = None;
        if let Some(profile) = &self.profile {
            let file = read_attention(&crate::persist::storage(cx), profile);
            if file != self.file {
                if self.settings().privacy == Privacy::Project
                    && file.as_ref().is_ok_and(|f| f.settings.privacy == Privacy::Minimal)
                {
                    self.withdraw_all(cx);
                }
                self.file = file;
                cx.notify();
            }
        }
        self.refresh(cx);
    }

    /// Relit les sources et l'heure, recalcule la projection, avise ce qui doit l'être.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_inner(None, cx);
    }

    fn refresh_inner(&mut self, mut checked: Option<NotifyPermission>, cx: &mut Context<Self>) {
        // Le store partagé a été remplacé (relance, tests) : suivre le nouveau.
        let previous = self.agents.entity_id();
        if let Some(agents) = AgentsStore::try_global(cx).filter(|a| a.entity_id() != self.agents.entity_id()) {
            self._agents = cx.observe(&agents, |this, _, cx| this.refresh(cx));
            self.agents = agents;
        }
        let (ready, profile) = {
            let a = self.agents.read(cx);
            let ready = a.connected && matches!(a.link, HarnessLink::Ready);
            (ready, ready.then(|| a.draft_profile()))
        };
        if previous != self.agents.entity_id() || ready != self.ready
            || (ready && profile != self.profile)
        {
            self.invalidate_notifications();
            checked = None;
            cx.notify();
        }
        self.ready = ready;
        if let Some(profile) = profile.filter(|p| self.profile.as_deref() != Some(p.as_str())) {
            self.withdraw_all(cx);
            self.file = read_attention(&crate::persist::storage(cx), &profile);
            self.profile = Some(profile);
            self.last_open = None;
            self.withdrawn.clear();
            self.notice = None;
        }
        self.follow_backlog(cx);
        let now = self.now();
        if let Some(permission) = checked {
            self.check_at = Some(now.saturating_add(WAKE_CHECK_MS));
            if self.permission.replace(permission) != Some(permission) {
                cx.notify();
            }
        } else if self.check_at.is_none_or(|at| at <= now) {
            self.check_permission(false, cx);
        }
        let Some(profile) = self.profile.clone() else {
            self.set_items(Vec::new(), cx);
            return;
        };
        self.agenda = self
            .backlog
            .as_ref()
            .map(|(_, b)| b.read(cx))
            .filter(|b| b.profile() == Some(profile.as_str()))
            .map(BacklogStore::agenda)
            .unwrap_or_default();
        self.sources = collect_sources(self.agents.read(cx), &self.agenda, &profile, &self.host, now);
        if !self.ready {
            self.sources.retain(|i| i.task.is_some());
        }
        self.reproject(now, cx);
        self.withdraw_resolved(cx);
        self.deliver(checked.is_some(), cx);
        self.schedule(cx);
    }

    /// Le backlog partagé, chargé pour le profil prêt : les échéances reviennent sans Board ouvert.
    fn follow_backlog(&mut self, cx: &mut Context<Self>) {
        let backlog = BacklogStore::global(cx);
        if self.backlog.as_ref().map(|(id, _)| *id) != Some(backlog.entity_id()) {
            self._backlog = Some(cx.observe(&backlog, |this, _, cx| this.refresh(cx)));
            self.backlog = Some((backlog.entity_id(), backlog.clone()));
        }
        if self.ready
            && let Some(profile) = self.profile.clone()
            && backlog.read(cx).profile() != Some(profile.as_str())
        {
            let storage = crate::persist::storage(cx);
            backlog.update(cx, |b, cx| {
                b.load(&storage, &profile);
                cx.notify();
            });
        }
    }

    fn reproject(&mut self, now: i64, cx: &mut Context<Self>) {
        let items = project(self.sources.clone(), self.file.as_ref().ok(), now);
        self.set_items(items, cx);
    }

    fn set_items(&mut self, items: Vec<AttentionItem>, cx: &mut Context<Self>) {
        if self.items != items {
            self.items = items;
            cx.notify();
        }
    }

    fn withdraw_all(&mut self, cx: &App) {
        if let Ok(file) = &self.file {
            for (key, entry) in &file.entries {
                if entry.via == Some(Delivery::System) && self.withdrawn.insert(key.clone()) {
                    self.notifier.withdraw(key, cx);
                }
            }
        }
    }

    /// Un avis système d'un élément résolu est retiré, une fois.
    fn withdraw_resolved(&mut self, cx: &App) {
        if !self.ready {
            return;
        }
        let Ok(file) = &self.file else { return };
        let live: HashSet<&str> = self
            .items
            .iter()
            .filter(|i| {
                file.settings.system
                    && !i.snoozed
                    && if i.is_reminder() {
                        file.settings.reminders
                    } else {
                        file.settings.decisions
                    }
            })
            .map(|i| i.id.as_str())
            .collect();
        let stale: Vec<String> = file
            .entries
            .iter()
            .filter(|(k, e)| {
                e.via == Some(Delivery::System) && !live.contains(k.as_str()) && !self.withdrawn.contains(*k)
            })
            .map(|(k, _)| k.clone())
            .collect();
        for key in stale {
            self.notifier.withdraw(&key, cx);
            self.withdrawn.insert(key);
        }
    }

    /// Écrit l'état du profil : verrou, relecture vérifiée, changement, écriture durable.
    /// Un verrou tenu ailleurs ou un fichier illisible refusent sans rien écrire.
    fn write<R>(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut AttentionFile) -> Result<R, String>,
    ) -> Result<R, String> {
        let profile = self.profile.clone().ok_or_else(no_profile)?;
        if let Err(e) = &self.file {
            return Err(e.clone());
        }
        let storage: Storage = crate::persist::storage(cx);
        let key = attention_storage_key(&profile);
        let _guard = storage.guard(&key).map_err(|_| busy())?;
        let mut fresh = match read_attention(&storage, &profile) {
            Ok(file) => file,
            Err(e) => {
                self.file = Err(e.clone());
                self.reproject(self.now(), cx);
                return Err(e);
            }
        };
        let out = change(&mut fresh)?;
        let now = self.now();
        let live: HashSet<&str> = self.items.iter().map(|i| i.id.as_str()).collect();
        fresh.entries.retain(|k, e| {
            let last = [
                e.read_ms,
                e.delivered_ms,
                e.snooze.as_ref().map(|s| s.set_ms.max(s.until.at_ms)),
            ]
            .into_iter()
            .flatten()
            .max();
            live.contains(k.as_str()) || last.is_none_or(|t| now.saturating_sub(t) < FORGET_MS)
        });
        storage.set_durable(&key, &fresh)?;
        let changed = self.file.as_ref().is_ok_and(|f| f.settings != fresh.settings);
        self.file = Ok(fresh);
        self.reproject(now, cx);
        if changed {
            cx.notify();
        }
        Ok(out)
    }

    /// Avise chaque occurrence due, une seule fois tous processus confondus : l'occurrence est
    /// écrite avant l'envoi, jamais réessayée à l'aveugle.
    fn deliver(&mut self, checked: bool, cx: &mut Context<Self>) {
        let Ok(file) = &self.file else { return };
        let settings = file.settings.clone();
        let now = self.now();
        let pending: Vec<AttentionItem> = self
            .items
            .iter()
            .filter(|i| i.pending(&settings, now))
            .cloned()
            .collect();
        if pending.is_empty() || self.profile.is_none() {
            return;
        }
        if settings.system && !checked && self.check_permission(false, cx) {
            return;
        }
        let system = self.ready && settings.system && self.permission().can_submit();
        let sent = self.write(cx, |fresh| {
            let mut sent = Vec::new();
            for item in pending {
                let occurrence = item.occurrence();
                // Le report a pu changer dans un autre processus avant le verrou.
                let mut item = item;
                item.state = fresh.entries.get(&item.id).cloned().unwrap_or_default();
                if item.occurrence() != occurrence || !item.pending(&fresh.settings, now) {
                    continue;
                }
                let entry = fresh.entries.entry(item.id.clone()).or_default();
                let blocked = if item.is_reminder() {
                    !fresh.settings.reminders
                } else {
                    !(fresh.settings.system && fresh.settings.decisions)
                };
                let via = match (blocked, system && fresh.settings.system) {
                    (true, _) => Delivery::Withheld,
                    (false, true) => Delivery::System,
                    (false, false) if item.is_reminder() => Delivery::InApp,
                    (false, false) => Delivery::Withheld,
                };
                *entry = EntryState {
                    delivered_for: Some(occurrence),
                    delivered_ms: Some(now),
                    // Les champs delivered_* identifient l'occurrence traitée, y compris
                    // pour Withheld. Seule une réponse positive autorise via = System.
                    via: Some(if via == Delivery::System { Delivery::Withheld } else { via }),
                    ..entry.clone()
                };
                sent.push((item, via));
            }
            Ok((sent, fresh.settings.privacy))
        });
        let (sent, privacy) = match sent {
            Ok(pair) => pair,
            Err(error) => {
                if self.notice.as_ref() != Some(&error) {
                    self.notice = Some(error);
                    cx.notify();
                }
                return;
            }
        };
        for (item, via) in sent {
            let alert = alert_for(&item, privacy);
            match via {
                Delivery::System => {
                    let epoch = self.notification_epoch;
                    let occurrence = item.occurrence();
                    match self.notifier.deliver(&alert, cx) {
                        Ok(Some(receipt)) => {
                            let transport = self.notifier.clone();
                            cx.spawn(async move |this, cx| {
                                let accepted = receipt.await;
                                let _ = this.update(cx, |s, cx| {
                                    s.refresh(cx);
                                    if s.notification_epoch != epoch {
                                        transport.withdraw(&item.id, cx);
                                        return;
                                    }
                                    s.confirm(item.id, occurrence, privacy, accepted, cx);
                                });
                            }).detach();
                        }
                        result => self.confirm(item.id, occurrence, privacy, result.is_ok(), cx),
                    }
                    continue;
                }
                Delivery::InApp => {
                    let key = alert.key.clone();
                    toast(
                        cx,
                        alert.body,
                        Tone::Info,
                        ToastOptions::action(ToastAction::new(tr("Open", "Ouvrir"), move |cx| {
                            activate_alert(&key, cx);
                        })),
                    );
                }
                Delivery::Withheld => continue,
            }
            cx.emit(AttentionEvent::Delivered {
                key: item.id.clone(),
                via,
            });
        }
    }

    fn confirm(
        &mut self,
        id: String,
        occurrence: i64,
        privacy: Privacy,
        accepted: bool,
        cx: &mut Context<Self>,
    ) {
        if !accepted {
            self.notifier.withdraw(&id, cx);
            self.check_permission(false, cx);
            self.notice = Some(tr(
                "The notification couldn’t be sent. Check the Board.",
                "L’avis n’a pas pu être envoyé. Consulte le Board.",
            ).into());
            cx.notify();
            return;
        }
        let Some(item) = self.item(&id).filter(|i| {
            self.ready && self.permission().can_submit() && !i.snoozed && i.occurrence() == occurrence
        }) else {
            self.notifier.withdraw(&id, cx);
            return;
        };
        let reminder = item.is_reminder();
        let now = self.now();
        let result = self.write(cx, |file| {
            let settings = &file.settings;
            if !settings.system || settings.privacy != privacy
                || !(if reminder { settings.reminders } else { settings.decisions })
            {
                return Ok(false);
            }
            let Some(entry) = file.entries.get_mut(&id) else { return Ok(false) };
            if entry.via != Some(Delivery::Withheld) || entry.delivered_for != Some(occurrence)
                || entry.snooze.as_ref().is_some_and(|s| s.until.at_ms != occurrence)
            {
                return Ok(false);
            }
            entry.via = Some(Delivery::System);
            entry.delivered_ms = Some(now);
            Ok(true)
        });
        if matches!(result, Ok(true)) {
            self.withdrawn.remove(&id);
            cx.emit(AttentionEvent::Delivered { key: id, via: Delivery::System });
        } else {
            self.notifier.withdraw(&id, cx);
            if let Err(error) = result {
                self.notice = Some(error);
                cx.notify();
            }
        }
    }

    /// La prochaine vérification : fin d'un report, échéance à venir, au plus tard dans une minute.
    fn schedule(&mut self, cx: &mut Context<Self>) {
        let now = self.now();
        let Some(next) = next_wake(&self.items, &self.agenda, now).into_iter().chain(self.check_at).min() else {
            self.timer = None;
            return;
        };
        let delay = next.saturating_sub(now).clamp(1, WAKE_CHECK_MS) as u64;
        self.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(delay)).await;
            let _ = this.update(cx, |s, cx| s.wake(cx));
        }));
    }

    /// Reporte un élément jusqu'à `until`. Ne répond à aucune demande ; une décision bloquante
    /// reste visible, seul son rappel est différé.
    pub fn snooze(&mut self, id: &str, until: Due, cx: &mut Context<Self>) -> Result<(), String> {
        if self.item(id).is_none() {
            return Err(gone());
        }
        let now = self.now();
        if until.at_ms <= now {
            return Err(past());
        }
        self.write(cx, |file| {
            let entry = file.entries.entry(id.to_string()).or_default();
            entry.read_ms = None;
            entry.snooze = Some(Snooze { until, set_ms: now });
            Ok(())
        })?;
        self.withdraw_resolved(cx);
        self.schedule(cx);
        Ok(())
    }

    /// Annule le report : l'élément revient tout de suite, sans nouvel avis.
    pub fn unsnooze(&mut self, id: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let item = self.item(id).ok_or_else(gone)?;
        let base = item.source.due.as_ref().map_or(0, |d| d.at_ms);
        let now = self.now();
        self.write(cx, |file| {
            if let Some(entry) = file.entries.get_mut(id)
                && entry.snooze.take().is_some()
                && entry.delivered_for != Some(base)
            {
                entry.delivered_for = Some(base);
                entry.delivered_ms = Some(now);
                entry.via = Some(Delivery::Withheld);
            }
            Ok(())
        })?;
        self.schedule(cx);
        Ok(())
    }

    /// Lu n'est pas traité : l'élément reste dans la liste, hors du badge s'il ne bloque rien.
    pub fn mark_read(&mut self, id: &str, cx: &mut Context<Self>) -> Result<(), String> {
        if self.item(id).is_none() {
            return Err(gone());
        }
        let now = self.now();
        self.write(cx, |file| {
            file.entries
                .entry(id.to_string())
                .or_default()
                .read_ms
                .get_or_insert(now);
            Ok(())
        })
    }

    /// Un contrôle encore à l’écran pendant une bascule ne modifie pas le profil suivant.
    pub fn edit_profile_settings(
        &mut self,
        profile: Option<&str>,
        change: impl FnOnce(&mut AttentionSettings),
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.refresh(cx);
        if !self.ready || profile != self.profile() {
            return Err(tr(
                "The profile changed or is offline. Reopen notifications.",
                "Le profil a changé ou est hors ligne. Rouvre les réglages des avis.",
            )
            .into());
        }
        let mut user_enabled = false;
        self.set_settings(|settings| {
            let was = settings.system;
            change(settings);
            user_enabled = !was && settings.system;
        }, cx)?;
        if user_enabled {
            self.check_permission(true, cx);
        }
        Ok(())
    }

    /// Change les réglages du profil. Activer les avis système pose une base : les demandes déjà
    /// présentes ne sont pas avisées après coup.
    pub fn set_settings(
        &mut self,
        change: impl FnOnce(&mut AttentionSettings),
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let now = self.now();
        let present: Vec<(String, i64)> = self
            .items
            .iter()
            .filter(|i| !i.is_reminder())
            .map(|i| (i.id.clone(), i.occurrence()))
            .collect();
        let redact = self.write(cx, |file| {
            let was = file.settings.clone();
            change(&mut file.settings);
            if file.settings.system && (!was.system || (file.settings.decisions && !was.decisions)) {
                for (id, occurrence) in present {
                    let entry = file.entries.entry(id).or_default();
                    if entry.delivered_for != Some(occurrence) {
                        *entry = EntryState {
                            delivered_for: Some(occurrence),
                            delivered_ms: Some(now),
                            via: Some(Delivery::Withheld),
                            ..entry.clone()
                        };
                    }
                }
            }
            Ok(was.privacy == Privacy::Project && file.settings.privacy == Privacy::Minimal)
        })?;
        if redact {
            self.withdraw_all(cx);
        }
        self.withdraw_resolved(cx);
        Ok(())
    }

    /// Ouvre l'élément d'une alerte après avoir relu l'état courant. Une demande déjà traitée
    /// n'est jamais représentée : le Board dit la décision actuelle. Rien n'est répondu.
    pub fn activate(&mut self, text: &str, cx: &mut Context<Self>) -> Activation {
        let Some(key) = AttentionKey::parse(text) else {
            return Activation::Invalid;
        };
        self.wake(cx);
        if !self.ready {
            self.notice = Some(
                tr(
                    "Reconnect to check this request. Nothing was opened.",
                    "Reconnecte-toi pour vérifier la demande. Rien n’a été ouvert.",
                )
                .into(),
            );
            self.filter = true;
            self.agents.update(cx, |s, cx| s.show_board(cx));
            cx.notify();
            return Activation::Disconnected;
        }
        if self.profile.as_deref() != Some(key.profile.as_str()) || key.host != self.host {
            self.notice = Some(
                tr(
                    "This alert belongs to another profile. Nothing was opened.",
                    "Cette alerte appartient à un autre profil. Rien n’a été ouvert.",
                )
                .into(),
            );
            cx.notify();
            return Activation::OtherProfile;
        }
        let now = self.now();
        let Some(item) = self.item(text).cloned() else {
            let other = self
                .items
                .iter()
                .any(|i| i.blocking() && i.source.session.as_deref() == Some(key.thread.as_str()));
            let known = self.agents.read(cx).tasks.contains_key(&key.thread);
            self.notice = Some(
                if other {
                    tr(
                        "This request was already handled. The session is now waiting for another decision.",
                        "Cette demande a déjà été traitée. La session attend maintenant une autre décision.",
                    )
                } else if known {
                    tr(
                        "This request was already handled. Nothing is waiting in this session.",
                        "Cette demande a déjà été traitée. Rien n’attend dans cette session.",
                    )
                } else {
                    tr(
                        "This alert was already handled and is no longer current.",
                        "Cette alerte a déjà été traitée et n’est plus d’actualité.",
                    )
                }
                .into(),
            );
            self.filter = true;
            self.agents.update(cx, |s, cx| s.show_board(cx));
            cx.notify();
            return Activation::Resolved { key: text.to_string() };
        };
        if self
            .last_open
            .as_ref()
            .is_some_and(|(last, at)| last == text && now.abs_diff(*at) < DOUBLE_ACTIVATION_MS as u64)
        {
            return Activation::AlreadyOpen;
        }
        self.last_open = Some((text.to_string(), now));
        self.notice = self.mark_read(text, cx).err();
        match item.source.session.clone() {
            Some(session) if item.blocking() => {
                let side = self
                    .agents
                    .read(cx)
                    .catalog
                    .get(&session)
                    .and_then(|e| e.side.clone())
                    .is_some();
                if side {
                    crate::settings::session_link::open_task(&session, cx);
                } else {
                    self.agents
                        .update(cx, |s, cx| s.reveal_request(&session, Some(key), cx));
                }
                Activation::Opened {
                    key: text.to_string(),
                    session,
                }
            }
            Some(session) => {
                self.agents.update(cx, |s, cx| s.open_session(&session, false, cx));
                Activation::Opened {
                    key: text.to_string(),
                    session,
                }
            }
            None => {
                self.filter = true;
                self.agents.update(cx, |s, cx| s.show_board(cx));
                cx.notify();
                Activation::Board { key: text.to_string() }
            }
        }
    }

    /// Le rappel système transporte un identifiant opaque. La clé complète reste sur ce poste.
    pub fn activate_tag(&mut self, tag: &str, cx: &mut Context<Self>) -> Activation {
        if tag.len() != 73 || !tag.starts_with("inser-v1-") || !tag.as_bytes()[9..].iter().all(u8::is_ascii_hexdigit) {
            return Activation::Invalid;
        }
        self.wake(cx);
        let id = self.file.as_ref().ok().and_then(|f| {
            f.entries
                .iter()
                .find(|(k, e)| e.via == Some(Delivery::System) && alert_tag(k) == tag)
                .map(|(k, _)| k.clone())
        });
        if let Some(id) = id {
            let outcome = self.activate(&id, cx);
            let bring_main = match &outcome {
                Activation::Opened { session, .. } => {
                    !self.agents.read(cx).is_detached(session)
                        && self.item(&id).is_some_and(|i| {
                            !i.blocking()
                                || self
                                    .agents
                                    .read(cx)
                                    .catalog
                                    .get(session)
                                    .is_some_and(|c| c.side.is_some())
                        })
                }
                Activation::Board { .. } | Activation::Resolved { .. } | Activation::Disconnected => true,
                _ => false,
            };
            if bring_main {
                self.agents
                    .update(cx, |_, cx| cx.emit(crate::store::AgentsEvent::FocusMain));
            }
            return outcome;
        }
        self.filter = true;
        self.notice = Some(
            tr(
                "This alert is no longer available on this profile.",
                "Cette alerte n’est plus disponible sur ce profil.",
            )
            .into(),
        );
        self.agents.update(cx, |s, cx| {
            s.show_board(cx);
            cx.emit(crate::store::AgentsEvent::FocusMain);
        });
        cx.notify();
        Activation::OtherProfile
    }
}

/// L'activation d'une alerte par le transport natif, un rappel ou une ligne de la palette.
pub fn activate_alert(key: &str, cx: &mut App) -> Activation {
    let store = AttentionStore::global(cx);
    store.update(cx, |s, cx| s.activate(key, cx))
}

/// Pose le transport des avis système (branchement natif d'`inser-app`, ou double de recette).
pub fn set_system_notifier(cx: &mut App, notifier: Rc<dyn SystemNotifier>) {
    let store = AttentionStore::global(cx);
    store.update(cx, |s, cx| s.set_notifier(notifier, cx));
}

/// Le réveil du système (branchement natif) : rattrape les échéances manquées.
pub fn system_woke(cx: &mut App) {
    if let Some(store) = AttentionStore::try_global(cx) {
        store.update(cx, |s, cx| s.wake(cx));
    }
}

/// Crée l'attention partagée : elle suit le store et le backlog, même sans Board ouvert.
pub fn init(cx: &mut App) {
    AttentionStore::global(cx);
}
