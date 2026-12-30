//! Volets, historique, réglages ouverts, menu d'une session (catalogue), suppression et
//! duplication (port de `store.ts`).

use inser_core::i18n::tr;
use inser_core::tr_format;

use gpui_kit::{Context, Task};

use super::*;
use super::panes::{Pane, next_repo};
use crate::catalog::{
    folder_key, forget, is_archived, is_hidden, set_archived, set_pinned, set_title, set_unread, sides_of,
    with_project, without_project,
};
use crate::compose::drafts::DraftsStore;
use crate::settings::pages::{NamedPage, is_engine_page, required_method, resolve_settings_page, same_page};
use crate::thread::agents::ChildKey;

/// US11 : la PR retenue pour chaque tâche, gardée dans le profil.
mod pr_links;
pub use pr_links::{PrMark, PrMarkState};
/// US35 : tâches avant session, délégation et rapprochement de l'admission.
mod backlog;
mod kept;
pub use kept::{KeptSession, kept_reason};
mod worktrees;
pub use worktrees::{WorktreesTarget, home_of};

/// US30 : groupes d'essais comparés, gardés dans le profil avant tout lancement.
pub(crate) mod comparison;

pub(super) enum PendingReveal {
    Quote(i64, u64, Option<String>),
    Parent(ChildLinks),
}

/// Cibles lues dans une fiche. Une position Bash est réutilisable après une annulation.
#[derive(Clone, PartialEq, Eq)]
pub struct ChildLinks {
    key: ChildKey,
    epoch: u64,
    generation: u64,
    profile: String,
    revision: i64,
    started: (i64, i64),
    parent: Option<(i64, String)>,
    grok_login: Option<i64>,
}

impl ChildLinks {
    pub fn parent_turn(&self) -> Option<u32> {
        self.parent.as_ref().map(|_| self.key.turn)
    }

    pub fn settings_engine(&self) -> Option<&'static str> {
        self.grok_login.map(|_| "grok")
    }
}

fn projects_error() -> &'static str {
    tr(
        "Could not update the project list. Check the local profile and reopen the window.",
        "Impossible de modifier la liste des projets. Vérifie le profil local et rouvre la fenêtre.",
    )
}

fn delete_link_changed() -> &'static str {
    tr("The connection changed. Check the session before trying again.", "La connexion a changé. Vérifie la session avant de réessayer.")
}

impl AgentsStore {
    /// Change d'écran à la demande de l'utilisateur : celui qu'on quitte entre dans l'historique.
    fn navigate(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Self)) {
        let before = self.screen();
        change(self);
        if !same_place(&before, &self.screen()) {
            self.past.push(before);
            if self.past.len() > HISTORY_MAX {
                let cut = self.past.len() - HISTORY_MAX;
                self.past.drain(..cut);
            }
            self.future.clear();
        }
        self.changed(cx);
    }

    pub(super) fn apply_screen(&mut self, screen: Screen) {
        self.view = screen.view;
        if self.view == View::Settings {
            self.select_settings_page(screen.settings_page);
        }
        self.last_view = screen.last_view;
        self.layout = screen.layout;
        self.panes = screen.panes;
        self.draft_panes = screen.draft_panes;
        self.other_draft_repos = screen.other_draft_repos;
        self.active = screen.active;
        self.active = self.active_pane();
        self.draft_repo = screen.draft_repo;
    }

    /// Même recherche pour la barre et pour l'action. Un retour ne reprend ni une session
    /// détachée dans une autre fenêtre, ni une session en cours de suppression.
    fn destination(&self, stack: &[Screen], here: &Screen, drafts: &DraftsStore) -> Option<(usize, Screen)> {
        let occupied = |slot: &DraftSlot| drafts.occupied(slot.key());
        for (index, previous) in stack.iter().enumerate().rev() {
            let mut screen = previous.clone();
            if screen.view == View::Settings {
                let page = resolve_settings_page(&screen.settings_page, self.settings_engines());
                if is_engine_page(&screen.settings_page) && !is_engine_page(&page) {
                    continue;
                }
                if let SettingsPage::Named(p) = &page
                    && required_method(*p).is_some_and(|method| !self.settings_method_offered(method))
                {
                    continue;
                }
                screen.settings_page = page;
            }
            let had_tasks = !screen.panes.is_empty();
            screen.retain_sessions(|id| self.can_move_session(id) && !self.is_detached(id));
            if screen.view == View::Sessions && had_tasks && screen.panes.is_empty() && screen.draft_panes.is_empty() {
                continue;
            }
            // L'historique garde la disposition. Un projet suit toujours le texte ou
            // les pièces jointes de son emplacement, même pendant leur lecture.
            if occupied(&DraftSlot::Primary) {
                screen.draft_repo.clone_from(&here.draft_repo);
            }
            screen.other_draft_repos.retain(|slot, _| !occupied(slot));
            for (slot, repo) in &here.other_draft_repos {
                if occupied(slot) {
                    screen.other_draft_repos.insert(*slot, repo.clone());
                }
            }
            if !same_place(here, &screen) {
                return Some((index, screen));
            }
        }
        None
    }

    /// Destinations accessibles (précédente, suivante), sans consommer les piles.
    pub fn history_available(&self, drafts: &DraftsStore) -> (bool, bool) {
        let here = self.screen();
        (self.destination(&self.past, &here, drafts).is_some(), self.destination(&self.future, &here, drafts).is_some())
    }

    fn travel(&mut self, back: bool, cx: &mut Context<Self>) {
        let here = self.screen();
        let drafts = DraftsStore::global(cx);
        let stack = if back { &self.past } else { &self.future };
        let Some((index, screen)) = self.destination(stack, &here, drafts.read(cx)) else { return };
        self.apply_screen(screen);
        if back {
            self.past.truncate(index);
            self.future.push(here);
        } else {
            self.future.truncate(index);
            self.past.push(here);
        }
        self.changed(cx);
    }

    /// La session appartient à une autre fenêtre, y compris si le lien vient de tomber.
    pub fn is_detached(&self, id: &str) -> bool {
        self.rt.detached.contains_key(id)
    }

    /// La session peut changer de fenêtre. Les chats latéraux restent avec leur fil parent.
    pub fn can_move_session(&self, id: &str) -> bool {
        self.tasks.contains_key(id) && !is_hidden(&self.catalog, id) && !self.deleting.contains(id)
    }

    /// La fenêtre secondaire est prête. Retire également le volet masqué en disposition « un volet ».
    pub fn detach_session(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        if !self.can_move_session(id) || self.is_detached(id) {
            return false;
        }
        self.drop_pane(id);
        self.rt.detached.insert(id.to_string(), self.tasks[id].repo.clone());
        self.see([id.to_owned()]);
        self.changed(cx);
        self.load_transcript(id, false, cx).detach();
        true
    }

    /// Fermeture de la fenêtre secondaire, sans toucher à la tâche, sa file ou son brouillon.
    pub fn forget_detached(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        if self.rt.detached.remove(id).is_none() {
            return false;
        }
        self.changed_volatile(cx);
        true
    }

    /// Dépôt depuis une autre fenêtre ou la liste. Une division ajoute un volet à l’extérieur.
    pub fn dock_session(&mut self, id: &str, edge: Option<SessionEdge>, cx: &mut Context<Self>) -> bool {
        let at = match edge {
            Some(SessionEdge::Left | SessionEdge::Top) => 0,
            Some(_) => self.pane_count(),
            None => self.active_position(),
        };
        self.dock_session_at(id, at, edge, cx)
    }

    pub fn dock_session_at(&mut self, id: &str, at: usize, edge: Option<SessionEdge>, cx: &mut Context<Self>) -> bool {
        if !self.can_move_session(id) || at >= self.pane_count() + usize::from(edge.is_some()) {
            return false;
        }
        let visible = self.shown_panes().iter().any(|task| task == id);
        if edge.is_some() && self.pane_count() >= MAX_PANES && !visible {
            return false;
        }
        self.rt.detached.remove(id);
        self.show_session(id, false, Some((at, edge)), cx);
        true
    }

    /// Ouvre une tâche dans le volet actif, ou dans l'autre volet (`beside`, Alt+clic) ; son point de non-lu part.
    pub fn open_session(&mut self, id: &str, beside: bool, cx: &mut Context<Self>) {
        if self.is_detached(id) {
            self.mark_read(id, cx);
            cx.emit(AgentsEvent::FocusDetached(id.to_string()));
            return;
        }
        self.show_session(id, beside, None, cx);
    }

    /// US08 : ouvre la session `id` (comme [`Self::open_session`]) et demande à son fil de
    /// montrer l'entrée `seq` d'une citation rouverte, puis émet [`AgentsEvent::RevealEntry`]. La
    /// demande attend le transcript et remplace la précédente de la même session. `false` :
    /// session inconnue, rien ne s'ouvre.
    pub fn reveal_entry(&mut self, id: &str, seq: i64, cx: &mut Context<Self>) -> bool {
        self.reveal_entry_at_version(id, seq, None, cx)
    }

    /// Pour une citation envoyée, la version se vérifie après chargement du fil.
    pub fn reveal_entry_at_version(&mut self, id: &str, seq: i64, version: Option<String>, cx: &mut Context<Self>) -> bool {
        if !self.tasks.contains_key(id) {
            return false;
        }
        self.rt.reveals.insert(id.to_owned(), PendingReveal::Quote(seq, self.epoch, version));
        self.open_session(id, false, cx);
        cx.emit(AgentsEvent::RevealEntry { task: id.to_owned(), seq });
        true
    }

    /// Le fil de `id` prend sa demande de révélation, une seule fois : `None` sans demande ou
    /// tant que le transcript de la même époque n'est pas chargé. Une demande d'une autre
    /// époque, ou dont l'entrée manque au transcript chargé, est [`EntryReveal::Missing`].
    pub fn take_reveal(&mut self, id: &str) -> Option<EntryReveal> {
        let request = self.rt.reveals.get(id)?;
        let log = self.logs.get(id).filter(|l| l.loaded);
        if matches!(request, PendingReveal::Quote(_, epoch, _) if *epoch == self.epoch) && log.is_none() {
            return None;
        }
        let (seq, epoch, version) = match self.rt.reveals.remove(id)? {
            PendingReveal::Quote(seq, epoch, version) => (seq, epoch, version),
            PendingReveal::Parent(seen) => {
                let turn = seen.key.turn;
                let seq = self.child_links(&seen.key).filter(|now| *now == seen).and_then(|now| now.parent).map(|(seq, _)| seq);
                return Some(EntryReveal::Parent { turn, seq });
            }
        };
        let found = epoch == self.epoch && log.is_some_and(|l| match &version {
            None => l.entries.iter().any(|e| e.seq == seq),
            Some(version) => crate::compose::references::sent::source_version(&l.entries, seq, None).as_ref() == Some(version),
        });
        Some(if found { EntryReveal::Found(seq) } else { EntryReveal::Missing(seq) })
    }

    /// Le premier message du tour, jamais la consigne de guidage ni le rang du tour.
    /// Les tours automatiques sans ouverture utilisateur gardent leur libellé simple.
    pub fn child_links(&self, key: &ChildKey) -> Option<ChildLinks> {
        let id = &key.task_id;
        self.connected_profile()?;
        if !self.connected || !self.session_connected(id) || self.switching_harness() || self.deleting.contains(id)
            || !self.rt.subscription.as_ref().is_some_and(Subscription::is_open)
            || self.turn_edit_busy(id) || self.rt.transcript_resets.contains_key(id)
        {
            return None;
        }
        let entries = &self.logs.get(id).filter(|l| l.loaded)?.entries;
        let (start, login) = key.sheet_source(entries)?;
        let parent = entries.iter().find(|e| e.turn == Some(i64::from(key.turn))).filter(|e| {
            e.seq > 0 && e.seq < start.seq && e.role == Role::User && e.origin.is_none() && e.message.is_none()
                && matches!(e.content.as_slice(), [Block::Text { text }] if !text.trim().is_empty())
        }).and_then(|e| crate::compose::references::sent::source_version(entries, e.seq, None).map(|version| (e.seq, version)));
        let grok_login = login.filter(|_| {
            let mut matching = self.engines.iter().filter(|e| e.id == "grok");
            !self.is_bash() && self.rt.session_source.is_some() && self.engines_read == EnginesRead::Loaded && self.read_only_service().is_none()
                && matching.next().is_some_and(|e| !e.trial && e.provider == "grok" && e.accounts && e.device_login())
                && matching.next().is_none() && self.child_stop_label(key).is_none()
        });
        if parent.is_none() && grok_login.is_none() { return None }
        Some(ChildLinks {
            key: key.clone(), epoch: self.epoch, generation: self.rt.generation,
            profile: self.draft_profile(), revision: self.transcript_revision(id),
            started: (start.seq, start.ts_ms), parent, grok_login,
        })
    }

    fn child_link_current(&self, seen: &ChildLinks, cx: &App) -> bool {
        let id = &seen.key.task_id;
        (self.is_detached(id) || self.view == View::Sessions && self.shown_panes().contains(id))
            && current_harness_client(cx).is_some_and(|client| self.rt.connected_to.as_ref().is_some_and(|c| c.same(&client)))
            && self.child_links(&seen.key).as_ref() == Some(seen)
    }

    pub fn show_child_turn(&mut self, seen: &ChildLinks, cx: &mut Context<Self>) {
        let id = &seen.key.task_id;
        let Some((seq, _)) = seen.parent.as_ref() else { return };
        if !self.child_link_current(seen, cx) {
            return Self::fail(cx, tr("The parent turn is no longer available.", "Le tour parent n’est plus disponible."));
        }
        self.rt.reveals.insert(id.clone(), PendingReveal::Parent(seen.clone()));
        self.open_session(id, false, cx);
        cx.emit(AgentsEvent::RevealEntry { task: id.clone(), seq: *seq });
    }

    pub fn show_child_settings(&mut self, seen: &ChildLinks, cx: &mut Context<Self>) {
        let Some(engine) = seen.settings_engine() else { return };
        if !self.child_link_current(seen, cx) {
            return Self::fail(cx, tr("Check the session and its engine again.", "Vérifie à nouveau la session et son moteur."));
        }
        self.open_settings(Some(SettingsPage::engine(engine)), cx);
        if self.is_detached(&seen.key.task_id) { cx.emit(AgentsEvent::FocusMain) }
    }

    /// Le défilement doit attendre le montage du fil dans sa propre fenêtre.
    pub fn open_decision(&mut self, id: &str, cx: &mut Context<Self>) {
        self.reveal_request(id, None, cx);
    }

    pub(crate) fn reveal_request(&mut self, id:&str, key:Option<crate::attention::AttentionKey>, cx:&mut Context<Self>) {
        if !self.can_move_session(id) || !self.waiting(id) {
            return;
        }
        if self.is_detached(id) {
            self.mark_read(id, cx);
        } else {
            self.show_session(id, false, None, cx);
        }
        cx.emit(match key {
            Some(target) => AgentsEvent::RevealRequest(target),
            None => AgentsEvent::RevealDecision(id.to_owned()),
        });
    }

    /// Ouvre un travailleur ou une bifurcation depuis une autre session. Une notification
    /// de bifurcation peut survivre à la suppression ou à l'archive de sa cible.
    pub fn open_related_session(&mut self, from: &str, target: &str, cx: &mut Context<Self>) {
        if !self.can_move_session(target) {
            return;
        }
        self.open_session(target, false, cx);
        if self.is_detached(from) && !self.is_detached(target) {
            cx.emit(AgentsEvent::FocusMain);
        }
    }

    fn show_session(&mut self, id: &str, beside: bool, drop: Option<(usize, Option<SessionEdge>)>, cx: &mut Context<Self>) {
        self.navigate(cx, |s| {
            s.view = View::Sessions;
            s.see([id.to_owned()]);
            let task = Pane::Task(id.to_owned());
            let mut items = s.all_panes();
            if let Some((at, Some(edge))) = drop {
                if !s.is_split() {
                    items = s.single_pane();
                }
                items.retain(|p| p != &task);
                let at = at.min(items.len());
                items.insert(at, task);
                s.layout = edge.layout();
                s.install_panes(items, at);
                return;
            }
            if let Some(index) = s.shown_panes().iter().position(|p| p == id) {
                s.active = index;
                return;
            }
            // Un clic conserve les autres volets masqués. Une nouvelle division part
            // du seul volet affiché, sans faire réapparaître les anciennes sessions.
            if beside && !s.is_split() {
                items = s.single_pane();
                s.layout = Layout::Cols;
            }
            items.retain(|p| p != &task);
            let at = if beside && !items.is_empty() {
                (s.active_position() + 1) % items.len().max(2)
            } else if s.layout == Layout::One {
                items.iter().position(|p| matches!(p, Pane::Task(_))).unwrap_or(0)
            } else {
                drop.map_or_else(|| s.active_position(), |(at, _)| at)
            };
            if let Some(slot) = items.get_mut(at) {
                *slot = task;
            } else {
                items.push(task);
            }
            s.install_panes(items, at);
        });
        cx.emit(AgentsEvent::SessionOpened(id.to_owned()));
        self.load_transcript(id, false, cx).detach();
    }

    fn single_pane(&self) -> Vec<Pane> {
        // Même sans tâche, le compositeur d’accueil contient déjà le premier brouillon.
        vec![match self.panes.first() {
            Some(id) => Pane::Task(id.clone()),
            None => Pane::Draft(self.draft_panes.first().map_or(DraftSlot::Primary, |d| d.slot)),
        }]
    }

    /// Renomme. Vide ou `None` rétablit le titre du harness s'il l'a fourni, sinon celui du transcript.
    pub fn rename_session(&mut self, id: &str, title: Option<&str>, cx: &mut Context<Self>) {
        if self.tasks.contains_key(id) {
            self.catalog = set_title(&self.catalog, id, title);
            self.changed(cx);
        }
    }

    pub fn pin_session(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        if self.tasks.contains_key(id) {
            self.catalog = set_pinned(&self.catalog, id, on);
            self.changed(cx);
        }
    }

    /// Point sur la carte jusqu'à la prochaine ouverture de la session.
    pub fn mark_unread(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.tasks.contains_key(id) {
            self.catalog = set_unread(&self.catalog, id, true);
            self.changed(cx);
        }
    }

    /// L'onglet a reçu le focus, sans navigation dans la fenêtre principale.
    pub fn mark_read(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.see([id.to_owned()]) {
            self.changed(cx);
        }
    }

    pub(crate) fn drop_pane(&mut self, id: &str) {
        self.rt.detached.remove(id);
        if self.panes.iter().any(|task| task == id) {
            let mut screen = self.screen();
            screen.retain_sessions(|task| task != id);
            self.apply_screen(screen);
        }
    }

    /// Archiver la mère ferait disparaître le seul accès à la décision du chat.
    fn side_waiting(&self, id: &str) -> bool {
        self.catalog.iter().any(|(side, entry)| {
            entry.side.as_deref() == Some(id) && entry.archived.is_none() && self.tasks.contains_key(side) && self.waiting(side)
        })
    }

    /// Archive : la session quitte la liste, les volets et le Board ; une notification propose
    /// « Annuler ». Refusé (`false`) pour une session qui attend une décision.
    pub fn archive_session(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        if !self.tasks.contains_key(id) || is_archived(&self.catalog, id) || self.waiting(id) {
            return false;
        }
        if self.side_waiting(id) {
            Self::toast(
                cx,
                tr(
                    "The side chat needs a decision. The session will stay visible.",
                    "Le chat latéral attend une décision. La session reste en vue.",
                ),
                Tone::Warning,
            );
            return false;
        }
        self.catalog = set_archived(&self.catalog, id, Some(crate::now_ms()));
        self.drop_pane(id);
        self.changed(cx);
        // Hors de vue, rien ne part seul : sa file attend « Reprendre ».
        self.hold_queue(id, cx);
        self.release_session(id, cx).detach();
        let id = id.to_string();
        Self::toast_action(cx, tr("Session archived", "Session archivée"), Tone::Info, tr("Undo", "Annuler"), move |s, cx| s.restore_session(&id, cx));
        true
    }

    pub fn restore_session(&mut self, id: &str, cx: &mut Context<Self>) {
        self.catalog = set_archived(&self.catalog, id, None);
        self.changed(cx);
    }

    /// Archive plusieurs sessions : celles qui attendent une décision restent en vue, et la
    /// notification le dit ; « Annuler » rend toutes celles archivées.
    pub fn archive_sessions(&mut self, ids: &[String], cx: &mut Context<Self>) -> ArchiveReport {
        let known: Vec<String> =
            ids.iter().filter(|id| self.tasks.contains_key(*id) && !is_archived(&self.catalog, id)).cloned().collect();
        let asking: Vec<String> = known.iter().filter(|id| self.waiting(id) || self.side_waiting(id)).cloned().collect();
        let archived: Vec<String> = known.iter().filter(|id| !asking.contains(id)).cloned().collect();
        let at = crate::now_ms();
        for id in &archived {
            self.catalog = set_archived(&self.catalog, id, Some(at));
            self.drop_pane(id);
        }
        if !archived.is_empty() {
            self.changed(cx);
        }
        for id in &archived {
            self.hold_queue(id, cx);
            self.release_session(id, cx).detach();
        }
        let kept = if asking.len() > 1 {
            tr_format!("{} need a decision and will stay visible", "{} attendent une décision et restent en vue", asking.len())
        } else {
            tr("1 needs a decision and will stay visible", "1 attend une décision et reste en vue").to_string()
        };
        if !archived.is_empty() {
            let head =
                if archived.len() > 1 { tr_format!("{} sessions archived", "{} sessions archivées", archived.len()) } else { tr("Session archived", "Session archivée").to_string() };
            let text = if asking.is_empty() { head } else { tr_format!("{head} · {kept}", "{head} ; {kept}") };
            let tone = if asking.is_empty() { Tone::Info } else { Tone::Warning };
            let back = archived.clone();
            Self::toast_action(cx, text, tone, tr("Undo", "Annuler"), move |s, cx| {
                for id in &back {
                    s.restore_session(id, cx);
                }
            });
        } else if !asking.is_empty() {
            let verb = if asking.len() > 1 { tr("These sessions need", "Attendent") } else { tr("This session needs", "Attend") };
            Self::toast(cx, tr_format!("{verb} a decision. Nothing was archived.", "{verb} une décision : rien n'est archivé"), Tone::Warning);
        }
        ArchiveReport { archived, waiting: asking }
    }

    // Pendant la relève, la file peut encore être uniquement sur disque. Vérifier
    // tout le lot, chats latéraux compris, avant de fermer le premier terminal.
    #[cfg(target_os = "macos")]
    fn blocked_deletion<'a>(&self, ids: impl Iterator<Item = &'a str>, cx: &mut Context<Self>) -> Option<(String, String)> {
        if !self.service_link.is_some_and(|link| link.writer) || self.queue_access().is_ok() {
            return None;
        }
        let destinations = self.destinations(cx);
        for id in ids {
            let queued = match &destinations {
                Ok(queued) => queued,
                Err(reason) => return Some((id.into(), reason.clone())),
            };
            if queued.contains(id) || sides_of(&self.catalog, id).iter().any(|side| self.tasks.contains_key(side) && queued.contains(side)) {
                return Some((id.into(), tr(
                    "Check the pending service commands before deleting a session with queued messages.",
                    "Vérifie les commandes en attente du service avant de supprimer une session avec des messages en file.",
                ).into()));
            }
        }
        None
    }

    /// `harness_delete` d'une session : elle ne quitte la fenêtre qu'après la réponse. `None` si
    /// c'est fait, sinon le refus du harness tel quel ; sans notification.
    fn delete_one(&mut self, id: &str, generation: u64, project: bool, cx: &mut Context<Self>) -> Task<Option<String>> {
        if !project {
            return self.delete_checked(id, generation, false, cx);
        }
        let check = self.check_projects(cx);
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            if let Err(error) = check.await {
                return Some(error.into());
            }
            match this.update(cx, |s, cx| s.delete_checked(&id, generation, true, cx)) {
                Ok(task) => task.await,
                Err(e) => Some(e.to_string()),
            }
        })
    }

    fn delete_checked(&mut self, id: &str, generation: u64, project: bool, cx: &mut Context<Self>) -> Task<Option<String>> {
        if self.rt.generation != generation {
            return Task::ready(Some(delete_link_changed().into()));
        }
        if !self.harness_offers("harness_delete") {
            return Task::ready(Some(
                tr(
                    "This harness cannot delete a session. You can archive it.",
                    "Ce harness ne peut pas supprimer de session. Tu peux l’archiver.",
                )
                .into(),
            ));
        }
        if self.deleting.contains(id) {
            return Task::ready(Some(tr("Deletion already in progress", "suppression déjà en cours").to_string()));
        }
        if self.fresh_context_sending(id) {
            return Task::ready(Some(tr("Wait for the current message before deleting.", "Attends l’envoi du message avant de supprimer la session.").into()));
        }
        #[cfg(target_os = "macos")]
        if let Some((_, reason)) = self.blocked_deletion(std::iter::once(id), cx) {
            return Task::ready(Some(reason));
        }
        // US34 : un dossier adopté par l'import d'historique reste hors du cycle de suppression.
        // Seule une session qui y travaille directement (hors worktree géré) pourrait l'atteindre.
        if let Some(task) = self.tasks.get(id)
            && self.meta.get(id).and_then(|m| m.placement) != Some(Placement::Worktree)
            && !crate::persist::imports::may_dispose(&crate::persist::storage(cx), &self.draft_profile(), std::path::Path::new(&task.repo))
        {
            return Task::ready(Some(
                tr(
                    "This session works in a folder adopted by a history import. Nothing was deleted: archive the session instead.",
                    "Cette session travaille dans un dossier adopté par un import d’historique. Rien n’est supprimé : archive plutôt la session.",
                )
                .into(),
            ));
        }
        self.deleting.insert(id.to_string());
        self.changed(cx);
        // Ses terminaux d'abord, fermés et attendus : un shell dans le worktree en bloquerait la suppression.
        let release = self.release_session(id, cx);
        let client = Self::client(cx);
        let profile = self.draft_profile();
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            release.await;
            let check = if project {
                match this.read_with(cx, |s, cx| s.check_projects(cx)) {
                    Ok(check) => check.await,
                    Err(e) => return Some(e.to_string()),
                }
            } else {
                Ok(())
            };
            let current = this.update(cx, |s, _| generation == s.rt.generation && s.harness_offers("harness_delete"));
            let result = if let Err(error) = check {
                Err(error.into())
            } else if matches!(current, Ok(true)) {
                client.delete(TaskCall::new(&id)).await
            } else {
                Err(delete_link_changed().into())
            };
            let follow = this.update(cx, |s, cx| {
                if generation == s.rt.generation {
                    s.deleting.remove(&id);
                    s.changed(cx);
                }
                let kept = result?;
                // Ce qu'elle laisse se dit même si la connexion a changé : les fichiers sont là.
                s.note_kept_copies(&id, profile, kept);
                // Un autre harness peut reprendre cet identifiant entre l'envoi et l'accusé.
                // Son brouillon reste intact et le reste du lot attend une nouvelle décision.
                if generation != s.rt.generation {
                    return Err(tr(
                        "Deletion was confirmed on the previous connection. Check the current list before continuing.",
                        "Suppression confirmée sur l’ancienne connexion. Vérifie la liste actuelle avant de poursuivre.",
                    )
                    .into());
                }
                // La session n'existe plus : son brouillon et sa file non plus.
                crate::compose::drafts::DraftsStore::global(cx).update(cx, |d, cx| d.drop_draft(&id, cx));
                s.forget_saved_drafts(&id, cx);
                s.cancel_fresh_context(&id, cx);
                s.drop_queue(&id, cx);
                let tab_profile = (s.connected_profile().is_some() && s.service_link.is_none()).then(|| s.draft_profile());
                crate::review::tabs::ReviewTabs::global(cx).update(cx, |t, cx| t.forget_session(&id, tab_profile.as_deref(), cx));
                crate::review::files::TaskFiles::global(cx).update(cx, |f, cx| f.forget(&id, cx));
                crate::review::files::compare::DiffCompare::global(cx).update(cx, |d, cx| d.forget(&id, cx));
                crate::review::side::SideChats::global(cx).update(cx, |chats, _| chats.forget(&id));
                // Ses chats latéraux n'ont plus de colonne où s'afficher : ils partent avec elle.
                // Pour un projet, le dialogue les a déjà inscrits dans le lot à confirmer.
                let sides = if project {
                    Vec::new()
                } else {
                    sides_of(&s.catalog, &id).into_iter().filter(|side| s.tasks.contains_key(side)).collect()
                };
                s.forget_plan(&id, cx);
                s.forget_rewind(&id, cx);
                s.forget_question_draft(&id, None, cx);
                s.removed(&id);
                // Retrait local seulement : la PR elle-même n'est pas touchée.
                s.forget_pr_links(&id, cx);
                s.changed(cx);
                cx.emit(AgentsEvent::SessionRemoved(id.clone()));
                Ok(sides)
            });
            match follow {
                Ok(Ok(sides)) => {
                    for side in sides {
                        if let Ok(task) = this.update(cx, |s, cx| s.delete_one(&side, generation, false, cx)) {
                            let this = this.clone();
                            cx.spawn(async move |cx| {
                                if let Some(refused) = task.await {
                                    let _ = this.update(cx, |_, cx| {
                                        Self::toast(cx, tr_format!("Side chat not deleted: {refused}", "Chat latéral non supprimé : {refused}"), Tone::Warning)
                                    });
                                }
                            })
                            .detach();
                        }
                    }
                    None
                }
                Ok(Err(e)) => Some(e),
                Err(e) => Some(e.to_string()),
            }
        })
    }

    /// Ce qui reste quand le harness a supprimé la tâche `id` : rien d'elle.
    fn removed(&mut self, id: &str) {
        self.tasks.shift_remove(id);
        self.logs.remove(id);
        self.rt.loading_transcripts.remove(id);
        self.rt.mode_reads.remove(id);
        self.rt.transcript_resets.remove(id);
        self.rt.transcript_revisions.remove(id);
        self.rt.conversation_revisions.remove(id);
        self.rt.harness_titles.remove(id);
        self.rt.kernel_roles.remove(id);
        self.changes.remove(id);
        self.rt.loading_changes.remove(id);
        self.rt.changes_revisions.remove(id);
        self.rt.measured_turns.remove(id);
        self.meta.remove(id);
        self.budgets.remove(id);
        self.goals.remove(id);
        self.echoes.remove(id);
        self.mode_choice.remove(id);
        self.forget_engine_choice(id);
        self.cut.remove(id);
        self.cards.retain(|key, card| {
            if card.task_id == id {
                self.rt.answering.remove(key);
                return false;
            }
            true
        });
        self.drop_questions(id);
        self.catalog = forget(&self.catalog, id);
        self.drop_pane(id);
    }

    /// Supprime définitivement (`harness_delete`). Rend `None` si c'est fait, sinon le refus.
    pub fn delete_session(&mut self, id: &str, cx: &mut Context<Self>) -> Task<Option<String>> {
        let task = self.delete_one(id, self.rt.generation, false, cx);
        cx.spawn(async move |this, cx| {
            let refused = task.await;
            if refused.is_none() {
                let _ = this.update(cx, |_, cx| Self::toast(cx, tr("Session deleted", "Session supprimée"), Tone::Success));
            }
            refused
        })
    }

    /// Supprime plusieurs sessions, une à la fois, dans l'ordre : le premier refus arrête la suite.
    pub fn delete_sessions(&mut self, ids: Vec<String>, cx: &mut Context<Self>) -> Task<DeleteReport> {
        self.delete_sessions_in_project(ids, false, cx)
    }

    /// Figer les chats avec leur mère avant le premier retrait. Ils restent
    /// chacun identifiables pour la reprise même après disparition de celle-ci.
    pub fn project_deletion_ids(&self, ids: &[String]) -> Vec<String> {
        let mut batch = Vec::new();
        let mut seen = HashSet::new();
        for id in ids {
            if seen.insert(id.clone()) {
                batch.push(id.clone());
            }
            for side in sides_of(&self.catalog, id) {
                if self.tasks.contains_key(&side) && seen.insert(side.clone()) {
                    batch.push(side);
                }
            }
        }
        batch
    }

    pub fn delete_sessions_in_project(&mut self, ids: Vec<String>, project: bool, cx: &mut Context<Self>) -> Task<DeleteReport> {
        let ids = if project { self.project_deletion_ids(&ids) } else { ids };
        #[cfg(target_os = "macos")]
        if let Some(failed) = self.blocked_deletion(ids.iter().map(String::as_str), cx) {
            return Task::ready(DeleteReport { deleted: Vec::new(), failed: Some(failed) });
        }
        // La confirmation vaut pour le lien courant, y compris si le premier appel est différé.
        let generation = self.rt.generation;
        cx.spawn(async move |this, cx| {
            let mut report = DeleteReport::default();
            for id in ids {
                let Ok(task) = this.update(cx, |s, cx| s.delete_one(&id, generation, project, cx)) else {
                    report.failed = Some((id, delete_link_changed().into()));
                    return report;
                };
                match task.await {
                    Some(error) => {
                        report.failed = Some((id, error));
                        return report;
                    }
                    None => report.deleted.push(id),
                }
            }
            report
        })
    }

    /// Le dernier checkpoint de la session, lu au journal ; `None` : aucun, ou journal illisible.
    pub fn last_checkpoint(&mut self, id: &str, cx: &mut Context<Self>) -> Task<Option<String>> {
        if !self.harness_offers("harness_fork_task") {
            return Task::ready(None);
        }
        let read = Self::client(cx).journal(JournalCall {
            limit: 1,
            kind: Some("checkpoint.created".into()),
            task_id: Some(id.to_string()),
            ..Default::default()
        });
        cx.spawn(async move |_, _| read.await.ok().and_then(|events| checkpoint_name(&events)))
    }

    /// Duplique depuis `checkpoint` : la copie, fermée, n'entre dans la liste qu'après la réponse
    /// du harness ; rend son id, ou `None` (refus affiché tel quel).
    pub fn fork_session(&mut self, id: &str, checkpoint: &str, cx: &mut Context<Self>) -> Task<Option<String>> {
        if !self.tasks.contains_key(id) || !self.harness_offers("harness_fork_task") {
            return Task::ready(None);
        }
        let generation = self.rt.generation;
        let call = Self::client(cx).fork_task(ForkCall {
            task_id: id.to_string(),
            checkpoint: checkpoint.to_string(),
            fork_id: fresh_task_id(),
        });
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let fork = match call.await {
                Ok(fork) => fork,
                Err(e) => {
                    cx.update(|cx| Self::fail(cx, e));
                    return None;
                }
            };
            this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return None;
                }
                s.adopt_fork(&id, fork.clone(), cx);
                let opened = fork.task_id.clone();
                Self::toast_action(cx, tr("Session forked", "Session dupliquée"), Tone::Success, tr("Open", "Ouvrir"), move |s, cx| {
                    s.open_session(&opened, false, cx)
                });
                Some(fork.task_id)
            })
            .ok()
            .flatten()
        })
    }

    /// Ajoute la copie que `harness_fork_task` a créée depuis `id`, fermée, nommée « … (copie) ».
    pub fn adopt_fork(&mut self, id: &str, fork: ForkView, cx: &mut Context<Self>) {
        let Some(source) = self.tasks.get(id).cloned() else { return };
        let view = TaskView {
            task_id: fork.task_id.clone(),
            repo: fork.repo.clone(),
            engine: source.engine.clone(),
            instance: source.instance.clone(),
            account: source.account.clone(),
            isolation: source.isolation,
            state: TaskState::Closed,
            error: None,
        };
        let meta = self.meta.get(id).cloned().unwrap_or_default();
        let title = tr_format!("{} (copy)", "{} (copie)", self.title_of(id));
        self.tasks.entry(fork.task_id.clone()).or_insert(view);
        // Une variante dans la copie sœur a un worktree Git, mais son Kernel
        // travaille sur place dans le dossier exact reçu pour cette nouvelle tâche.
        let detached = fork.worktree && !self.works_in_copy(&fork.task_id);
        self.meta.insert(
            fork.task_id.clone(),
            TaskMeta {
                model: meta.model,
                effort: meta.effort,
                mode: meta.mode,
                placement: Some(if detached { Placement::Worktree } else { Placement::Folder }),
                fast: None,
                engine: meta.engine,
            },
        );
        self.catalog = set_title(&self.catalog, &fork.task_id, Some(&title));
        self.changed(cx);
        self.load_transcript(&fork.task_id, false, cx).detach();
    }

    fn another_for_pane(&self, taken: &[String]) -> Option<String> {
        another(listed_tasks(&self.tasks, &self.catalog).filter(|t| !self.is_detached(&t.task_id)), taken)
    }

    /// Le + ouvre un espace de rédaction. Aucune autre tâche n'est lue, créée ou lancée.
    pub fn add_pane(&mut self, cx: &mut Context<Self>) {
        if self.view != View::Sessions || self.pane_count() >= MAX_PANES {
            return;
        }
        self.navigate(cx, |s| {
            let mut items = if s.is_split() { s.all_panes() } else { s.single_pane() };
            let Some(slot) = DraftSlot::ALL.into_iter().find(|slot| {
                !items.contains(&Pane::Draft(*slot)) && !s.rt.starting_drafts.values().any(|pending| pending == slot)
            }) else { return };
            let at = items.len();
            items.push(Pane::Draft(slot));
            if !s.is_split() {
                s.layout = Layout::Cols;
            } else if items.len() == MAX_PANES {
                s.layout = Layout::Grid;
            }
            s.install_panes(items, at);
        });
    }

    /// Ouvre les dépôts vérifiés dans des volets vides. Préparer toutes les affectations avant
    /// de modifier l'écran : une place manquante laisse la sélection et les brouillons intacts.
    pub fn open_repository_drafts(
        &mut self, origin: DraftSlot, primary: &str, projects: &[String], cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        let changed = tr(
            "The active draft or connection changed. Review the folders and try again.",
            "Le brouillon actif ou la connexion a changé. Vérifie les dossiers et réessaie.",
        );
        if self.view != View::Sessions || !self.connected || self.link != HarnessLink::Ready || self.switching_harness()
            || self.bash_paths_remote() || self.read_only_service().is_some()
            || self.draft_slot(self.active_pane()) != Some(origin) || self.draft_project(origin).map(String::as_str) != Some(primary)
            || self.rt.starting_drafts.values().any(|slot| *slot == origin) || projects.is_empty()
        {
            return Err(changed);
        }
        let drafts = DraftsStore::global(cx);
        let d = drafts.read(cx);
        if !d.loaded || d.read_incomplete() || d.picking_folder(origin.key()) {
            return Err(tr("Wait for the drafts to finish loading and try again.", "Attends la fin du chargement des brouillons et réessaie."));
        }
        let full = tr(
            "Not enough free panes. Close unused panes or remove folders. Existing drafts are unchanged.",
            "Pas assez de volets libres. Ferme les volets inutilisés ou retire des dossiers. Tes brouillons restent intacts.",
        );
        let mut items = self.all_panes();
        if items.is_empty() {
            items = self.single_pane();
        }
        if projects.len() > MAX_PANES.saturating_sub(items.len()) {
            return Err(full);
        }
        let mut assignments = Vec::new();
        let mut seen = std::collections::HashSet::from([folder_key(primary)]);
        for project in projects {
            if project.is_empty() || crate::derive::harness_copy(project).is_some() || !seen.insert(folder_key(project)) {
                return Err(tr(
                    "Choose distinct projects outside session copies.",
                    "Choisis des projets distincts en dehors des copies de session.",
                ));
            }
            let slot = self.available_drafts().filter(|slot| {
                !items.contains(&Pane::Draft(*slot)) && !self.staged_worktrees.contains_key(slot) && !self.has_managed_choice(*slot)
                    && !self.has_continuation(*slot)
                    && !d.occupied(slot.key()) && !d.picking_folder(slot.key()) && d.correction_id(slot.key()).is_none()
                    && self.draft_project(*slot).is_none_or(|kept| kept == project)
            }).min_by_key(|slot| self.draft_project(*slot).is_none()).ok_or(full)?;
            items.push(Pane::Draft(slot));
            assignments.push((slot, project.clone()));
        }
        let focus = items.iter().position(|pane| pane == &Pane::Draft(origin)).ok_or(changed)?;
        self.navigate(cx, |s| {
            for (slot, project) in assignments {
                s.assign_draft_project(slot, Some(project));
            }
            s.layout = if items.len() > 2 { Layout::Grid } else { Layout::Cols };
            s.install_panes(items, focus);
        });
        Ok(())
    }

    pub fn set_layout(&mut self, layout: Layout, cx: &mut Context<Self>) {
        // La liste a pu changer depuis l’ouverture du menu.
        if layout == Layout::TwoLeft && (self.view != View::Sessions || self.retained_pane_count() != 3) {
            return;
        }
        if layout != Layout::One && self.panes.len() == 1 && self.draft_panes.is_empty() {
            if let Some(next) = self.another_for_pane(&self.panes) {
                self.panes.push(next);
            } else if let Some(slot) = DraftSlot::ALL.into_iter().find(|slot| !self.rt.starting_drafts.values().any(|p| p == slot)) {
                self.draft_panes.push(DraftPane { at: 1, slot });
                self.active = 1;
            }
        }
        self.layout = layout;
        self.active = self.active_pane();
        self.changed(cx);
    }

    /// Ouvre la session la plus récente dans le volet voisin.
    pub fn split_pane(&mut self, index: usize, cx: &mut Context<Self>) {
        let shown = self.shown_panes();
        if index >= shown.len() {
            return;
        }
        let Some(next) = self.another_for_pane(&shown) else { return };
        let mut items = if self.is_split() { self.all_panes() } else { self.single_pane() };
        if self.layout == Layout::One {
            self.layout = Layout::Cols;
        }
        let from = self.pane_order().iter().position(|&i| i == index).unwrap_or(0);
        let at = (from + 1) % items.len().max(2);
        if at == items.len() {
            items.push(Pane::Task(next));
        } else {
            items[at] = Pane::Task(next);
        }
        self.install_panes(items, at);
        self.changed(cx);
    }

    pub fn focus_pane(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.active != index && index < self.pane_count() {
            self.active = index;
            self.changed(cx);
        }
    }

    pub fn show_board(&mut self, cx: &mut Context<Self>) {
        self.navigate(cx, |s| s.view = View::Board);
    }

    /// Revient à l'écran précédent (vue, tâches des volets).
    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        self.travel(true, cx);
    }

    /// Refait le dernier retour.
    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        self.travel(false, cx);
    }

    /// Affiche les réglages du mode Agents sur `page` ou, à l'ouverture, sur « Nouvelles sessions ».
    /// Déjà ouverts : change de page si `page` est donnée.
    pub fn open_settings(&mut self, page: Option<SettingsPage>, cx: &mut Context<Self>) {
        // Les verrous des pages suivent le fichier tel qu'il est maintenant.
        self.reread_policy_file(cx);
        if self.view == View::Settings {
            if let Some(page) = page {
                self.show_settings_page(page, cx);
            }
            return;
        }
        self.navigate(cx, |s| {
            s.last_view = match s.view {
                View::Board => WorkView::Board,
                _ => WorkView::Sessions,
            };
            s.view = View::Settings;
            s.select_settings_page(page.unwrap_or_default());
        });
    }

    /// Ouvre la page Développement sur ce drapeau, même si elle est déjà affichée.
    pub fn open_settings_flag(&mut self, flag: &str, cx: &mut Context<Self>) {
        self.settings_flag = Some(flag.into());
        self.open_settings(Some(SettingsPage::Named(NamedPage::Flags)), cx);
        self.changed(cx);
    }

    /// Referme les réglages : retour à la vue précédente.
    pub fn close_settings(&mut self, cx: &mut Context<Self>) {
        self.navigate(cx, |s| {
            if s.view == View::Settings {
                s.view = s.last_view.into();
            }
        });
    }

    pub fn toggle_settings(&mut self, cx: &mut Context<Self>) {
        if self.view == View::Settings {
            self.close_settings(cx);
        } else {
            self.open_settings(None, cx);
        }
    }

    /// Change de page (la page d'un moteur déplie la liste des moteurs).
    pub fn show_settings_page(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        if same_page(&self.settings_page, &page) {
            return;
        }
        self.navigate(cx, |s| s.select_settings_page(page));
    }

    fn select_settings_page(&mut self, page: SettingsPage) {
        if is_engine_page(&page) {
            self.settings_engines_open = true;
        }
        self.settings_page = page;
    }

    /// Échap : page d'un moteur → liste des moteurs ; sinon referme les réglages.
    pub fn settings_back(&mut self, cx: &mut Context<Self>) {
        if self.view != View::Settings {
            return;
        }
        if is_engine_page(&resolve_settings_page(&self.settings_page, &self.engines)) {
            self.show_settings_page(SettingsPage::Named(NamedPage::Engines), cx);
        } else {
            self.close_settings(cx);
        }
    }

    /// Replie ou déplie les moteurs sous « Agents » (`None` : bascule).
    pub fn toggle_settings_engines(&mut self, open: Option<bool>, cx: &mut Context<Self>) {
        self.settings_engines_open = open.unwrap_or(!self.settings_engines_open);
        self.changed(cx);
    }

    pub fn toggle_nav(&mut self, cx: &mut Context<Self>) {
        self.nav_open = !self.nav_open;
        self.changed(cx);
    }

    /// Range la liste en boîte ou par projet (template Studio).
    pub fn set_session_grouping(&mut self, grouping: crate::session_list::Grouping, cx: &mut Context<Self>) {
        self.session_grouping = grouping;
        let _ = crate::persist::storage(cx).set_json(crate::session_list::GROUPING_KEY, &grouping);
        self.changed_volatile(cx);
    }

    /// Replie ou déplie un projet de l'arbre.
    pub fn toggle_project(&mut self, key: &str, cx: &mut Context<Self>) {
        crate::session_list::toggle_key(&mut self.folded_projects, key);
        self.keep_projects(cx);
    }

    /// Replie exactement ces projets de l'arbre (aucun : tout est déplié).
    pub fn fold_projects(&mut self, keys: Vec<String>, cx: &mut Context<Self>) {
        self.folded_projects = keys;
        self.keep_projects(cx);
    }

    /// Épingle un projet en tête de l'arbre, après ceux qui le sont déjà, ou le désépingle.
    pub fn pin_project(&mut self, key: &str, on: bool, cx: &mut Context<Self>) {
        if self.pinned_projects.iter().any(|k| k == key) != on {
            crate::session_list::toggle_key(&mut self.pinned_projects, key);
            self.keep_projects(cx);
        }
    }

    /// Garde les plis et les épingles de l'arbre.
    fn keep_projects(&mut self, cx: &mut Context<Self>) {
        let storage = crate::persist::storage(cx);
        let _ = storage.set_json(crate::session_list::FOLDED_PROJECTS_KEY, &self.folded_projects);
        let _ = storage.set_json(crate::session_list::PINNED_PROJECTS_KEY, &self.pinned_projects);
        self.changed_volatile(cx);
    }

    /// Retire un projet de la barre : `ids` (ses sessions montrées) sont archivées, rien n'est
    /// supprimé. « Annuler » les rend, et le projet avec elles. Une session qui attend une décision
    /// reste en vue, donc son projet aussi.
    pub fn remove_project(&mut self, path: &str, ids: &[String], cx: &mut Context<Self>) {
        if let Err(error) = self.try_forget_project(Some(path), cx) {
            Self::toast(cx, error, Tone::Warning);
            return;
        }
        if ids.is_empty() {
            let back = path.to_string();
            Self::toast_action(cx, tr("Project removed", "Projet retiré"), Tone::Info, tr("Undo", "Annuler"), move |s, cx| s.add_project(&back, cx));
        } else {
            self.archive_sessions(ids, cx);
        }
    }

    pub fn toggle_context(&mut self, cx: &mut Context<Self>) {
        self.context_open = !self.context_open;
        self.changed(cx);
    }

    /// Ouvre ou ferme le panneau de contexte (rien si c'est déjà le cas).
    pub fn set_context_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.context_open != open {
            self.context_open = open;
            self.changed(cx);
        }
    }

    /// Cible la fenêtre propriétaire du fil. Ouvrir un outil active aussi son volet.
    pub fn set_session_context(&mut self, task_id: &str, open: bool, cx: &mut Context<Self>) {
        if self.is_detached(task_id) {
            cx.emit(AgentsEvent::DetachedContext { task_id: task_id.to_string(), open });
            // Une nouvelle ligne de diff peut être demandée dans un panneau déjà ouvert.
            self.changed_volatile(cx);
            return;
        }
        if open && self.view == View::Sessions
            && let Some(at) = self.shown_panes().iter().position(|p| p == task_id)
        {
            self.active = at;
        }
        self.context_open = open;
        self.changed(cx);
    }

    /// Une préférence relue, y compris 224 px, reste prioritaire sur les deux templates.
    pub fn apply_nav_default(&mut self, width: f64, cx: &mut Context<Self>) {
        if !self.nav_width_chosen && let Some(w) = width_in(width, NAV_WIDTH) && w != self.nav_width {
            self.nav_width = w;
            cx.notify();
        }
    }

    /// Largeur choisie à la poignée, bornée (224–360).
    pub fn set_nav_width(&mut self, width: f64, cx: &mut Context<Self>) {
        if let Some(w) = width_in(width, NAV_WIDTH) {
            self.nav_width = w;
            self.nav_width_chosen = true;
            self.changed(cx);
        }
    }

    /// La remise à zéro rend la largeur au template, y compris au prochain lancement.
    pub fn reset_nav_width(&mut self, default: f64, cx: &mut Context<Self>) {
        if let Some(w) = width_in(default, NAV_WIDTH) {
            self.nav_width = w;
            self.nav_width_chosen = false;
            self.changed(cx);
        }
    }

    /// Le rendu borne les colonnes sans écraser la préférence quand la fenêtre rétrécit.
    pub fn set_pane_left_ratio(&mut self, ratio: Option<f64>, cx: &mut Context<Self>) {
        if ratio == self.pane_left_ratio || ratio.is_some_and(|r| !super::pure::valid_pane_left_ratio(r)) {
            return;
        }
        self.pane_left_ratio = ratio;
        self.changed(cx);
    }

    /// Largeur choisie à la poignée, au moins 320 px ; le plafond (ce qui laisse au fil sa
    /// largeur minimale) dépend de la fenêtre et s'applique au rendu.
    pub fn set_context_width(&mut self, width: f64, cx: &mut Context<Self>) {
        if let Some(w) = width_in(width, CONTEXT_WIDTH) {
            self.context_width = Some(w);
            self.changed(cx);
        }
    }

    /// Retour au défaut proportionnel (double-clic ou Entrée sur la poignée) : la largeur n'est
    /// plus « choisie ».
    pub fn reset_context_width(&mut self, cx: &mut Context<Self>) {
        self.context_width = None;
        self.changed(cx);
    }

    /// Repli par la poignée (glissée nettement sous le minimum) : la largeur d'avant le geste,
    /// `before`, est remise (le glissement a pu la ramener au minimum), puis la même bascule que
    /// le bouton de la barre de titre. Sans effet si le panneau est déjà fermé.
    pub fn collapse_context(&mut self, before: Option<f64>, cx: &mut Context<Self>) {
        if !self.context_open {
            return;
        }
        self.context_width = before;
        self.toggle_context(cx);
    }

    /// La carte du fil et la fiche résument toujours le diff de session. Le choisir dès le
    /// clic écarte aussi une comparaison en vol, même si l'onglet n'est pas encore monté.
    pub fn show_session_changes(&mut self, task_id: &str, path: Option<String>, cx: &mut Context<Self>) {
        use crate::review::files::compare::{DiffCompare, DiffScope};
        DiffCompare::global(cx).update(cx, |d, cx| d.choose(task_id, DiffScope::Session, cx)).detach();
        self.open_changes(task_id, path, cx);
    }

    /// Ouvre l'onglet Changements de `task_id` (son volet devient actif s'il est affiché), sur `path`.
    pub fn show_changes(&mut self, task_id: &str, path: Option<String>, cx: &mut Context<Self>) {
        if path.is_some() {
            self.show_session_changes(task_id, path, cx);
        } else {
            self.open_changes(task_id, None, cx);
        }
    }

    fn open_changes(&mut self, task_id: &str, path: Option<String>, cx: &mut Context<Self>) {
        crate::review::tabs::ReviewTabs::global(cx)
            .update(cx, |t, cx| t.show(task_id, crate::review::tabs::ReviewTab::Changes, cx));
        let tick = self.changes_focus.as_ref().map_or(0, |f| f.tick) + 1;
        self.changes_focus = Some(ChangesFocus { task_id: task_id.to_string(), path, tick });
        self.set_session_context(task_id, true, cx);
    }

    /// « + » : le fil vide et son compositeur, rattaché à `repo` ou sans projet (`None`).
    pub fn new_session(&mut self, repo: Option<String>, cx: &mut Context<Self>) {
        self.navigate(cx, |s| {
            s.view = View::Sessions;
            s.panes.clear();
            s.draft_panes.clear();
            s.active = 0;
            s.draft_repo = repo.map(crate::derive::session_project);
        });
    }

    /// « Nouvelle session », sans projet désigné : dans celui de la session du volet actif, ou du
    /// fil déjà en rédaction. « Sans projet » se choisit ensuite dans le compositeur.
    pub fn new_session_here(&mut self, cx: &mut Context<Self>) {
        let active = self.active_pane();
        if let Some(slot) = self.draft_slot(active) {
            self.show_draft(slot, self.draft_project(slot).cloned(), cx);
        } else if let Some(project) = self.active_project() {
            self.new_session_in(project.repo, cx);
        } else {
            // Le journal restauré peut encore référencer une tâche absente du harness.
            self.new_session(self.draft_repo.clone(), cx);
        }
    }

    /// Une fenêtre détachée fournit sa propre tâche, même si la fenêtre principale
    /// affiche le brouillon d'un autre projet.
    pub fn new_session_for_task(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(repo) = self.tasks.get(id).map(next_repo) else { return };
        self.new_session_in(repo, cx);
    }

    fn new_session_in(&mut self, repo: Option<String>, cx: &mut Context<Self>) {
        let drafts = DraftsStore::global(cx);
        let project = repo.as_deref().map(folder_key);
        let same = self.available_drafts().find(|slot| {
            drafts.read(cx).occupied(slot.key()) && self.draft_project(*slot).map(|p| folder_key(p)) == project
        });
        if let Some(slot) = same {
            self.show_draft(slot, self.draft_project(slot).cloned(), cx);
            return;
        }
        if let Some(slot) = self.free_draft(cx) {
            self.show_draft(slot, repo, cx);
        }
    }

    /// Les brouillons dont aucun envoi n'est en cours.
    fn available_drafts(&self) -> impl Iterator<Item = DraftSlot> + '_ {
        DraftSlot::ALL.into_iter().filter(|slot| !self.rt.starting_drafts.values().any(|p| p == slot))
    }

    /// Un brouillon vide ; aucun : le dit.
    pub(super) fn free_draft(&self, cx: &mut Context<Self>) -> Option<DraftSlot> {
        let drafts = DraftsStore::global(cx);
        let free = self.available_drafts().find(|slot| !drafts.read(cx).occupied(slot.key()) && !self.has_managed_choice(*slot) && !self.has_continuation(*slot));
        if free.is_none() {
            Self::toast(cx, tr(
                "All drafts are in use. Send or clear a draft and try again.",
                "Tous les brouillons sont occupés. Envoie ou vide un brouillon et réessaie.",
            ), Tone::Warning);
        }
        free
    }

    pub(super) fn show_draft(&mut self, slot: DraftSlot, repo: Option<String>, cx: &mut Context<Self>) {
        if slot == DraftSlot::Primary {
            self.new_session(repo, cx);
            return;
        }
        self.navigate(cx, |s| {
            s.view = View::Sessions;
            s.install_panes(vec![Pane::Draft(slot)], 0);
            s.assign_draft_project(slot, repo);
        });
    }

    /// US34 : les volets de brouillon dont l'envoi démarre une session ; jamais choisis pour y
    /// copier des extraits.
    pub fn starting_draft_slots(&self) -> Vec<DraftSlot> {
        let mut slots: Vec<DraftSlot> = self.rt.starting_drafts.values().copied().collect();
        slots.sort();
        slots.dedup();
        slots
    }

    /// US34 : montre le brouillon `slot` (rempli d'extraits importés) avec son projet. Rien n'est
    /// envoyé ni démarré. Faux, sans effet, si ce volet démarre une session.
    pub fn open_draft(&mut self, slot: DraftSlot, repo: Option<String>, cx: &mut Context<Self>) -> bool {
        if self.rt.starting_drafts.values().any(|starting| *starting == slot) {
            return false;
        }
        self.show_draft(slot, repo, cx);
        true
    }

    /// Le projet du fil à venir, choisi dans son compositeur.
    pub fn set_draft_repo(&mut self, repo: Option<String>, cx: &mut Context<Self>) {
        self.draft_repo = repo.map(crate::derive::session_project);
        self.changed(cx);
    }

    pub fn set_session_query(&mut self, query: impl Into<String>, cx: &mut Context<Self>) {
        self.session_query = query.into();
        self.changed(cx);
    }

    /// Palette Ctrl+K du mode Agents ouverte (hors de l'historique).
    pub fn set_palette_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.palette_open = open;
        self.palette_page = crate::palette::PalettePage::Home;
        self.changed_volatile(cx);
    }

    pub fn open_palette(&mut self, page: crate::palette::PalettePage, cx: &mut Context<Self>) {
        self.palette_open = true;
        self.palette_page = page;
        self.changed_volatile(cx);
    }

    /// Dialogue « Ajouter un projet » ouvert.
    pub fn set_adding_project(&mut self, open: bool, cx: &mut Context<Self>) {
        self.adding_project = open;
        self.changed(cx);
    }

    fn projects_guard(storage: &persist::Storage, expected: &Option<Vec<String>>) -> Result<Option<persist::Guard>, &'static str> {
        let failed = projects_error();
        let guard = storage.guard(PROJECTS_KEY).map_err(|_| failed)?;
        if storage.projects().map_err(|_| failed)?.as_ref() != expected.as_ref() {
            return Err(tr(
                "The project list changed in another window. Reopen this window before editing it.",
                "La liste des projets a changé dans une autre fenêtre. Rouvre cette fenêtre avant de la modifier.",
            ));
        }
        Ok(guard)
    }

    /// Relire avant chaque effet. Le verrou ne traverse ni Git ni les appels au harness.
    pub fn check_projects(&self, cx: &App) -> Task<Result<(), &'static str>> {
        let storage = persist::storage(cx);
        let expected = self.rt.saved_projects.clone();
        cx.background_executor().spawn(async move { Self::projects_guard(&storage, &expected).map(drop) })
    }

    fn change_projects(&mut self, next: Vec<String>, cx: &mut Context<Self>) -> Result<(), &'static str> {
        let storage = persist::storage(cx);
        let _guard = Self::projects_guard(&storage, &self.rt.saved_projects)?;
        if self.projects == next {
            return Ok(());
        }
        let failed = projects_error();
        if !crate::catalog::valid_projects(&next)
            || serde_json::to_vec(&next).map_err(|_| failed)?.len() as u64 > persist::Storage::PROJECTS_LIMIT
        {
            return Err(failed);
        }
        storage.set_private_durable(PROJECTS_KEY, &next).map_err(|_| failed)?;
        self.rt.saved_projects = Some(next.clone());
        self.projects = next;
        Ok(())
    }

    /// Le dialogue doit pouvoir rester ouvert si le catalogue refuse la modification.
    pub fn try_add_project(&mut self, path: &str, cx: &mut Context<Self>) -> Result<(), &'static str> {
        self.change_projects(with_project(&self.projects, path), cx)?;
        self.changed(cx);
        Ok(())
    }

    /// Garde un projet ajouté, en tête.
    pub fn add_project(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Err(error) = self.try_add_project(path, cx) {
            Self::toast(cx, error, Tone::Warning);
        }
    }

    /// Oublie un projet : catalogue et filtre ; `None` : les sessions sans projet (filtre seul).
    pub fn forget_project(&mut self, path: Option<&str>, cx: &mut Context<Self>) {
        if let Err(error) = self.try_forget_project(path, cx) {
            Self::toast(cx, error, Tone::Warning);
        }
    }

    pub fn try_forget_project(&mut self, path: Option<&str>, cx: &mut Context<Self>) -> Result<(), &'static str> {
        let key = path.map(folder_key).unwrap_or_default();
        if let Some(path) = path {
            self.change_projects(without_project(&self.projects, path), cx)?;
        }
        self.project_filter.retain(|k| *k != key);
        self.folded_projects.retain(|k| *k != key);
        self.pinned_projects.retain(|k| *k != key);
        self.keep_projects(cx);
        self.changed(cx);
        Ok(())
    }

    /// Ne montre que ces projets ; aucun : tous.
    pub fn set_project_filter(&mut self, keys: Vec<String>, cx: &mut Context<Self>) {
        self.project_filter = keys;
        self.changed(cx);
    }

    /// Ajoute ou retire un projet du filtre ; `None` : tous les projets.
    pub fn toggle_project_filter(&mut self, key: Option<&str>, cx: &mut Context<Self>) {
        match key {
            None => self.project_filter.clear(),
            Some(k) => {
                if let Some(at) = self.project_filter.iter().position(|x| x == k) {
                    self.project_filter.remove(at);
                } else {
                    self.project_filter.push(k.to_string());
                }
            }
        }
        self.changed(cx);
    }
}
