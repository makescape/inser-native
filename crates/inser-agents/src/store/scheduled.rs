//! Ce qui a fini sans l'utilisateur. Le service en arrière-plan fait travailler des sessions Inser
//! fermé : celles de ses règles programmées ([`inser_core::harness::schedule`]) et celles qu'on a
//! quittées en plein tour. À la réouverture, une session finie entre-temps est non lue, comme si la
//! fenêtre avait vu finir son tour ; celle d'une règle en garde le nom ([`CatalogEntry::rule`]).
//!
//! Le registre des règles est lu à chaque rattachement, puis quand une nouvelle arrive d'une session
//! que la fenêtre ne connaît pas : une règle qui part pendant qu'Inser est ouvert y apparaît aussi.
//!
//! [`CatalogEntry::rule`]: crate::catalog::CatalogEntry::rule

use std::collections::{HashMap, HashSet};

use gpui_kit::Context;
use inser_core::harness::schedule::{Outcome, RegistryView};

use super::AgentsStore;
use crate::catalog::{is_hidden, set_awaited, set_rule, set_unread};
use crate::harness::TaskState;

#[derive(Default)]
pub(super) struct RuleSessions {
    /// Le nom de la règle qui a lancé chaque session, d'après le registre du service.
    names: HashMap<String, String>,
    /// Les sessions inconnues pour lesquelles le registre a été lu sur ce lien.
    asked: HashSet<String>,
    /// Les sessions dont cette fenêtre a vu finir un tour : elle les a déjà signalées.
    ended: HashSet<String>,
}

impl RuleSessions {
    pub(super) fn disconnected(&mut self) {
        self.asked.clear();
    }
}

/// Session → nom de sa règle, dans la version qui l'a lancée.
fn rule_names(view: &RegistryView) -> impl Iterator<Item = (String, String)> + '_ {
    view.registry.occurrences.iter().filter_map(|o| {
        let (Outcome::Admitted { receipt, .. } | Outcome::Finished { receipt, .. }) = &o.outcome else { return None };
        let rule = view.registry.rules.iter().find(|r| r.id == o.rule)?;
        let name = rule.version(o.revision).or(rule.latest()).map_or(rule.id.as_str(), |v| v.spec.name.as_str());
        Some((receipt.clone(), name.to_owned()))
    })
}

impl AgentsStore {
    /// La règle programmée qui a lancé `id`.
    pub fn rule_of(&self, id: &str) -> Option<&str> {
        self.catalog.get(id)?.rule.as_deref()
    }

    /// `id` est le départ d'une règle, connu du registre.
    pub(super) fn rule_started(&self, id: &str) -> bool {
        self.rt.rules.names.contains_key(id)
    }

    /// Un tour de `id` commence ou finit sous cette fenêtre. Sans service, il s'arrête avec elle : il
    /// n'y aura rien à signaler à la réouverture.
    pub(super) fn await_turn(&mut self, id: &str, now: TaskState) {
        match now {
            TaskState::Starting => return,
            TaskState::Running => {}
            _ => {
                self.rt.rules.ended.insert(id.to_owned());
            }
        }
        self.catalog = set_awaited(&self.catalog, id, now == TaskState::Running && self.service_link.is_some());
    }

    /// Le lien vient de s'établir et les sessions sont connues : celles qui travaillaient quand la
    /// fenêtre les a quittées et ont fini depuis sont non lues, puis le registre dit celles des règles.
    pub(super) fn welcome_back(&mut self, cx: &mut Context<Self>) {
        let persistent = self.service_link.is_some();
        for (id, state) in self.tasks.iter().map(|(id, t)| (id.clone(), t.state)).collect::<Vec<_>>() {
            let awaited = self.catalog.get(&id).is_some_and(|e| e.awaited);
            match state {
                TaskState::Starting => {}
                TaskState::Running if awaited == persistent || is_hidden(&self.catalog, &id) => {}
                TaskState::Running => self.catalog = set_awaited(&self.catalog, &id, persistent),
                _ if awaited => {
                    self.catalog = set_awaited(&self.catalog, &id, false);
                    if persistent {
                        self.signal(&id);
                    }
                }
                _ => {}
            }
        }
        self.changed(cx);
        self.read_rules(None, cx);
    }

    /// Non lue, sauf sous les yeux de l'utilisateur ou hors de sa liste.
    fn signal(&mut self, id: &str) {
        if !is_hidden(&self.catalog, id) && !self.watched(id) {
            self.catalog = set_unread(&self.catalog, id, true);
        }
    }

    /// Une nouvelle de `id`, que la fenêtre ne connaît pas : le registre dit si une règle l'a lancée.
    pub(super) fn ask_rules(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.service_link.is_some() && self.rt.rules.asked.insert(id.to_owned()) {
            self.read_rules(Some(id.to_owned()), cx);
        }
    }

    fn read_rules(&mut self, unknown: Option<String>, cx: &mut Context<Self>) {
        if self.service_link.is_none() || !Self::client(cx).is_real() || cx.try_global::<inser_ui::core::CoreHandle>().is_none() {
            return;
        }
        let generation = self.rt.generation;
        let read = inser_ui::core::run(cx, |core| async move { inser_core::harness::harness_rules(&core.harness, None).await });
        cx.spawn(async move |this, cx| {
            let view = read.await;
            let _ = this.update(cx, |s, cx| {
                if s.rt.generation != generation {
                    return;
                }
                match (view, unknown) {
                    (Ok(Some(view)), unknown) => s.learn_rules(&view, unknown.as_deref(), cx),
                    // Un départ en cours occupe le service : la prochaine nouvelle de la session relit.
                    (Err(_), Some(id)) => {
                        s.rt.rules.asked.remove(&id);
                    }
                    _ => {}
                }
            });
        })
        .detach();
    }

    /// Ce que le registre dit des sessions. `unknown` : celle dont une nouvelle est arrivée.
    pub(super) fn learn_rules(&mut self, view: &RegistryView, unknown: Option<&str>, cx: &mut Context<Self>) {
        self.rt.rules.names.extend(rule_names(view));
        for id in self.tasks.keys().filter(|id| self.rule_started(id)).cloned().collect::<Vec<_>>() {
            self.mark_rule_session(&id);
        }
        self.changed(cx);
        if let Some(id) = unknown.filter(|id| self.rule_started(id) && !self.tasks.contains_key(*id)) {
            self.adopt_worker(id.to_owned(), cx);
        }
    }

    /// Une fois par session : le nom de sa règle, et ce que la fenêtre n'a pas vu finir.
    pub(super) fn mark_rule_session(&mut self, id: &str) {
        let Some(name) = self.rt.rules.names.get(id).filter(|_| self.rule_of(id).is_none()) else { return };
        self.catalog = set_rule(&self.catalog, id, name);
        match self.tasks.get(id).map(|t| t.state) {
            Some(TaskState::Running) => self.await_turn(id, TaskState::Running),
            Some(TaskState::Idle | TaskState::Failed | TaskState::Closed) if !self.rt.rules.ended.contains(id) => self.signal(id),
            _ => {}
        }
    }
}
