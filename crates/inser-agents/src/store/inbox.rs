//! Ce que la liste des sessions retient de chacune : lue, classée, reportée (règles :
//! [`crate::inbox`]). Rien de cela ne touche au harness : une session classée ou reportée garde son
//! moteur, sa file et son worktree.

use std::time::Duration;

use gpui_kit::Context;
use inser_core::i18n::tr;
use inser_core::tr_format;

use super::{AgentsStore, PrMarkState, View};
use crate::catalog::{CatalogEntry, is_hidden, set_resumed, set_settled, set_snoozed, set_unread, set_visited};
use crate::derive::{DisplayState, last_activity};
use crate::harness::TaskState;
use crate::inbox::{Facts, RowStatus, SHELVES_KEY, Shelf};

/// Le temps laissé pour annuler un rangement, au pied de la barre latérale.
pub const UNDO_FOR: Duration = Duration::from_secs(5);

/// Le dernier rangement, tant qu'on peut l'annuler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Undo {
    /// « Classée », « 3 reportées ».
    pub label: String,
    /// Les entrées d'avant.
    before: Vec<(String, Option<CatalogEntry>)>,
    stamp: u64,
}

impl AgentsStore {
    /// Ce que la liste lit de `id`. `state` : son état d'affichage, déjà connu de l'appelant.
    pub fn inbox_facts(&self, id: &str, state: DisplayState, pr: Option<PrMarkState>) -> Facts<'_> {
        Facts {
            state,
            question: self.question_for(id).is_some(),
            entry: self.catalog.get(id),
            activity: last_activity(id, self.logs.get(id).map(|l| l.entries.as_slice())),
            pr_done: matches!(pr, Some(PrMarkState::Merged | PrMarkState::Closed)),
        }
    }

    /// `id` est sous les yeux de l'utilisateur.
    pub(super) fn watched(&self, id: &str) -> bool {
        self.window_focused && (self.is_detached(id) || (self.view == View::Sessions && self.shown_panes().iter().any(|p| p == id)))
    }

    /// La fenêtre principale est devant, en mode Agents, ou ne l'est plus : ce qui s'y affiche devient
    /// lu.
    pub fn set_window_focused(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.window_focused == on {
            return;
        }
        self.window_focused = on;
        if on {
            // L'administrateur a pu corriger ou retirer les règles pendant qu'on regardait ailleurs.
            self.reread_policy_file(cx);
        }
        if on && self.view == View::Sessions && self.see(self.shown_panes().to_vec()) {
            self.changed(cx);
        }
    }

    /// Ces sessions sont ouvertes à l'écran. Rend `true` si l'une avait quelque chose de neuf.
    pub(crate) fn see(&mut self, ids: impl IntoIterator<Item = String>) -> bool {
        let now = crate::now_ms();
        let mut fresh = false;
        for id in ids {
            let Some(task) = self.tasks.get(&id) else { continue };
            let facts = self.inbox_facts(&id, crate::derive::display_state(task.state, self.waiting(&id)), None);
            let (failed, woke) = (facts.status(now) == Some(RowStatus::Failed), facts.woke(now));
            if failed || woke || facts.entry.is_some_and(|e| e.unread) {
                self.catalog = set_visited(&self.catalog, &id, failed, woke, now);
                fresh = true;
            }
        }
        fresh
    }

    /// Un tour commence ou finit. `stopped` : l'utilisateur l'a arrêté lui-même.
    pub(crate) fn note_turn(&mut self, id: &str, before: Option<TaskState>, stopped: bool) {
        let Some(now) = self.tasks.get(id).map(|t| t.state) else { return };
        if before == Some(now) || is_hidden(&self.catalog, id) {
            return;
        }
        self.await_turn(id, now);
        match now {
            // `Starting` prépare aussi une session qu'on ne fait qu'ouvrir : elle reste rangée.
            TaskState::Running => self.catalog = set_resumed(&self.catalog, id),
            TaskState::Idle if before == Some(TaskState::Running) && !stopped && !self.watched(id) => {
                self.catalog = set_unread(&self.catalog, id, true);
            }
            TaskState::Failed if self.watched(id) => {
                self.catalog = set_visited(&self.catalog, id, true, false, crate::now_ms());
            }
            _ => {}
        }
    }

    /// Change le rangement de `ids`, et garde de quoi l'annuler quelques secondes.
    fn arrange(&mut self, ids: &[String], label: impl Fn(usize) -> String, change: impl Fn(&mut Self, &str), cx: &mut Context<Self>) -> usize {
        let mut before = vec![];
        for id in ids.iter().filter(|id| self.tasks.contains_key(*id)).cloned().collect::<Vec<_>>() {
            let entry = self.catalog.get(&id).cloned();
            change(self, &id);
            if self.catalog.get(&id) != entry.as_ref() {
                before.push((id, entry));
            }
        }
        let changed = before.len();
        if changed == 0 {
            return 0;
        }
        let stamp = self.undo.as_ref().map_or(1, |undo| undo.stamp + 1);
        self.undo = Some(Undo { label: label(changed), before, stamp });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNDO_FOR).await;
            let _ = this.update(cx, |s, cx| {
                if s.undo.as_ref().is_some_and(|undo| undo.stamp == stamp) {
                    s.undo = None;
                    s.changed_volatile(cx);
                }
            });
        })
        .detach();
        self.changed(cx);
        changed
    }

    /// Rend leur place aux sessions du dernier rangement.
    pub fn undo_arrange(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(undo) = self.undo.take() else { return false };
        for (id, entry) in undo.before {
            match entry {
                Some(entry) => self.catalog.insert(id, entry),
                None => self.catalog.remove(&id),
            };
        }
        self.changed(cx);
        true
    }

    /// Classe ces sessions. Celles qui travaillent ou attendent une réponse restent en vue.
    pub fn settle_sessions(&mut self, ids: &[String], cx: &mut Context<Self>) -> usize {
        let now = crate::now_ms();
        let label = |n| if n > 1 { tr_format!("{n} settled", "{n} classées") } else { tr("Settled", "Classée").into() };
        self.arrange(
            ids,
            label,
            |s, id| {
                let busy = s.tasks.get(id).is_some_and(|t| matches!(t.state, TaskState::Running | TaskState::Starting));
                if !busy && !s.waiting(id) {
                    s.catalog = set_settled(&s.catalog, id, true, now);
                }
            },
            cx,
        )
    }

    /// Déplace une famille de Studio sans toucher à l'activité ni figer le tri des autres.
    /// `cards` est l'ordre affiché. Une section vide n'a pas de voisine.
    pub fn move_inbox_card(&mut self, id: &str, cards: &[String], target: Option<(&str, bool)>, pinned: bool, cx: &mut Context<Self>) -> bool {
        use crate::catalog::CardOrder;
        let roots: Vec<_> = cards.iter().map(String::as_str)
            .filter(|id| self.can_move_session(id) && self.coordinator_in(id).is_none()).collect();
        if !roots.contains(&id) { return false; }
        let pin = |key: &str| self.catalog.get(key).is_some_and(|e| e.pinned);
        let activity = |key: &str| last_activity(key, self.logs.get(key).map(|l| l.entries.as_slice()));
        let order = |key: &str| self.catalog.get(key).and_then(|e| e.order_at(activity(key)));
        let stamp = |key: &str| order(key).map_or_else(|| activity(key).unwrap_or(0), |o| o.slot);
        let mut next: Vec<_> = roots.iter().copied().filter(|key| *key != id).collect();
        let (index, slot) = match target {
            Some((anchor, after)) if pin(anchor) == pinned => {
                let Some(at) = next.iter().position(|key| *key == anchor) else { return false };
                (at + usize::from(after), stamp(anchor))
            }
            None if next.iter().all(|key| pin(key) != pinned) => (if pinned { 0 } else { next.len() }, activity(id).unwrap_or(0)),
            _ => return false,
        };
        next.insert(index, id);
        if next == roots && pin(id) == pinned { return false; }
        let now = crate::now_ms();
        let changed_pin = pinned != pin(id);
        let mut ranks = std::collections::HashMap::new();
        let mut changes = vec![];
        for key in next {
            let moved = key == id;
            let group = if moved { (pinned, slot) } else { (pin(key), stamp(key)) };
            let rank = ranks.entry(group).or_insert(0);
            if moved {
                changes.push((key.to_owned(), CardOrder { slot, rank: *rank, placed: now.max(activity(id).unwrap_or(0)) }));
            } else if let Some(old) = order(key).filter(|old| old.rank != *rank) {
                changes.push((key.to_owned(), CardOrder { rank: *rank, ..old }));
            }
            *rank += 1;
        }
        if changed_pin {
            self.catalog = crate::catalog::set_pinned(&self.catalog, id, pinned);
            if !pinned {
                self.catalog = set_settled(&self.catalog, id, false, now);
            }
        }
        for (key, order) in changes {
            self.catalog.entry(key).or_default().card_order = Some(order);
        }
        self.changed(cx);
        true
    }

    /// Remet ces sessions en vue.
    pub fn unsettle_sessions(&mut self, ids: &[String], cx: &mut Context<Self>) {
        let now = crate::now_ms();
        for id in ids.iter().filter(|id| self.tasks.contains_key(*id)) {
            self.catalog = set_settled(&self.catalog, id, false, now);
        }
        self.changed(cx);
    }

    /// Reporte ces sessions jusqu'à `until` (ms). Celles qui attendent une réponse restent en vue.
    pub fn snooze_sessions(&mut self, ids: &[String], until: i64, cx: &mut Context<Self>) -> usize {
        let now = crate::now_ms();
        if until <= now || until > crate::inbox::FOREVER {
            return 0;
        }
        let label = |n| if n > 1 { tr_format!("{n} snoozed", "{n} reportées") } else { tr("Snoozed", "Reportée").into() };
        self.arrange(
            ids,
            label,
            |s, id| {
                if !s.waiting(id) {
                    s.catalog = set_snoozed(&s.catalog, id, Some(until), now);
                }
            },
            cx,
        )
    }

    /// Réveille ces sessions tout de suite.
    pub fn wake_sessions(&mut self, ids: &[String], cx: &mut Context<Self>) {
        let now = crate::now_ms();
        for id in ids.iter().filter(|id| self.tasks.contains_key(*id)) {
            self.catalog = set_snoozed(&self.catalog, id, None, now);
        }
        self.changed(cx);
    }

    /// Quand le tour en cours de `id` est parti (ms) : le message qui l'a ouvert. Une consigne reçue
    /// depuis porte le même tour et ne le fait pas repartir de zéro, comme dans le fil.
    pub fn working_since(&self, id: &str) -> Option<i64> {
        let mut messages = self.logs.get(id)?.entries.iter().rev().filter(|e| e.role == crate::harness::Role::User && e.ts_ms > 0);
        let last = messages.next()?;
        Some(messages.take_while(|e| last.turn.is_some() && e.turn == last.turn).last().unwrap_or(last).ts_ms)
    }

    /// Le prochain réveil d'une session reportée (ms), pour que la liste se redessine à l'heure.
    pub fn next_wake(&self, now: i64) -> Option<i64> {
        self.catalog.values().filter_map(|e| e.snoozed).filter(|until| *until > now && *until < crate::inbox::FOREVER).min()
    }

    /// Garde la recherche en cours dans l'historique ; `forget` : l'efface.
    pub fn remember_search(&mut self, forget: bool, cx: &mut Context<Self>) {
        let next = if forget { vec![] } else { crate::search::remember(&self.recent_searches, &self.session_query) };
        if next != self.recent_searches {
            self.recent_searches = next;
            let _ = crate::persist::storage(cx).set_json(crate::search::RECENT_KEY, &self.recent_searches);
            self.changed_volatile(cx);
        }
    }

    /// Déplie ou replie une section du bas de la liste.
    pub fn toggle_shelf(&mut self, shelf: Shelf, cx: &mut Context<Self>) {
        if self.open_shelves.contains(&shelf) {
            self.open_shelves.retain(|s| *s != shelf);
        } else {
            self.open_shelves.push(shelf);
        }
        let _ = crate::persist::storage(cx).set_json(SHELVES_KEY, &self.open_shelves);
        self.changed_volatile(cx);
    }
}
