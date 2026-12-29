//! L’ordre physique sert au dépôt. L’index logique continue de désigner une vraie
//! tâche dans `panes`, ou un brouillon après la dernière tâche.

use super::*;
use crate::compose::drafts::DraftsStore;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Pane {
    Task(String),
    Draft(DraftSlot),
}

fn order(tasks: usize, drafts: &[DraftPane]) -> Vec<usize> {
    let mut indices: Vec<_> = (0..tasks).collect();
    for (i, draft) in drafts.iter().enumerate() {
        indices.insert(draft.at, tasks + i);
    }
    indices
}

fn read(tasks: &[String], drafts: &[DraftPane]) -> Vec<Pane> {
    order(tasks.len(), drafts)
        .into_iter()
        .map(|i| match tasks.get(i) {
            Some(id) => Pane::Task(id.clone()),
            None => Pane::Draft(drafts[i - tasks.len()].slot),
        })
        .collect()
}

fn write(items: Vec<Pane>, focus: usize, tasks: &mut Vec<String>, drafts: &mut Vec<DraftPane>) -> usize {
    debug_assert!(items.len() <= MAX_PANES);
    let focus = focus.min(items.len().saturating_sub(1));
    tasks.clear();
    drafts.clear();
    for (at, item) in items.into_iter().enumerate() {
        match item {
            Pane::Task(id) => tasks.push(id),
            Pane::Draft(slot) => drafts.push(DraftPane { at, slot }),
        }
    }
    order(tasks.len(), drafts).get(focus).copied().unwrap_or_default()
}

/// Le projet d'une session de plus après `task` : le sien, pas la copie que le harness a faite pour
/// elle ; aucun si elle n'en a pas.
pub(super) fn next_repo(task: &TaskView) -> Option<String> {
    (!crate::derive::is_loose(&task.task_id, &task.repo)).then(|| crate::derive::session_project(task.repo.clone()))
}

impl Layout {
    pub(super) fn for_pane_count(self, count: usize) -> Self {
        match self {
            Self::Grid | Self::TwoLeft if count < 3 => Self::Cols,
            Self::TwoLeft if count > 3 => Self::Grid,
            _ => self,
        }
    }
}

impl Screen {
    /// Conserver l’identité de l’actif et les emplacements des brouillons lors d’une
    /// reconnexion ou d’un retour à un écran dont certaines tâches ont disparu.
    pub(super) fn retain_sessions(&mut self, keep: impl Fn(&str) -> bool) {
        let mut items = read(&self.panes, &self.draft_panes);
        let mut focus = order(self.panes.len(), &self.draft_panes).iter().position(|&i| i == self.active).unwrap_or(0);
        for at in (0..items.len()).rev() {
            if let Pane::Task(id) = &items[at] && !keep(id) {
                items.remove(at);
                if at < focus {
                    focus -= 1;
                }
            }
        }
        self.active = write(items, focus, &mut self.panes, &mut self.draft_panes);
        self.layout = self.layout.for_pane_count(self.panes.len() + self.draft_panes.len());
        if self.layout == Layout::One {
            self.active = 0;
        }
    }
}

impl AgentsStore {
    /// Inclut les volets masqués temporairement par la disposition à un volet.
    pub fn retained_pane_count(&self) -> usize {
        (self.panes.len() + self.draft_panes.len()).max(1)
    }

    pub fn pane_count(&self) -> usize {
        if self.layout == Layout::One { 1 } else { self.retained_pane_count() }
    }

    pub fn is_split(&self) -> bool {
        self.pane_count() > 1
    }

    pub fn has_draft_pane(&self) -> bool {
        self.is_split() && !self.draft_panes.is_empty()
    }

    pub fn keeps_draft(&self, slot: DraftSlot) -> bool {
        self.draft_panes.iter().any(|d| d.slot == slot)
            || (self.draft_panes.is_empty() && self.panes.is_empty() && slot == DraftSlot::Primary)
    }

    pub fn draft_slot(&self, index: usize) -> Option<DraftSlot> {
        if index >= self.pane_count() {
            return None;
        }
        if self.panes.is_empty() && self.draft_panes.is_empty() {
            return Some(DraftSlot::Primary);
        }
        self.draft_panes.get(index.checked_sub(self.panes.len())?).map(|d| d.slot)
    }

    pub fn draft_index(&self, slot: DraftSlot) -> Option<usize> {
        (0..self.pane_count()).find(|&i| self.draft_slot(i) == Some(slot))
    }

    pub fn draft_project(&self, slot: DraftSlot) -> Option<&String> {
        match slot {
            DraftSlot::Primary => self.draft_repo.as_ref(),
            _ => self.other_draft_repos.get(&slot),
        }
    }

    /// Le projet d'une session connue du harness ; aucun pour une session sans projet.
    pub fn session_project(&self, id: &str) -> Option<String> { self.tasks.get(id).and_then(next_repo) }

    pub fn set_draft_project(&mut self, slot: DraftSlot, repo: Option<String>, cx: &mut Context<Self>) {
        self.assign_draft_project(slot, repo);
        self.changed(cx);
    }

    pub(super) fn assign_draft_project(&mut self, slot: DraftSlot, repo: Option<String>) {
        let repo = repo.map(crate::derive::session_project);
        // Le worktree annoncé vaut pour le dépôt d'où il devait partir.
        if self.draft_project(slot) != repo.as_ref() {
            self.staged_worktrees.remove(&slot);
        }
        if slot == DraftSlot::Primary {
            self.draft_repo = repo;
        } else if let Some(repo) = repo {
            self.other_draft_repos.insert(slot, repo);
        } else {
            self.other_draft_repos.remove(&slot);
        }
    }

    /// La session du volet actif et son projet. Retenus tant qu'elle y est, même si le harness ne la
    /// connaît pas ou n'a pas encore répondu.
    pub(super) fn active_project(&self) -> Option<PaneProject> {
        let id = self.panes.get(self.active_pane())?;
        match self.tasks.get(id) {
            Some(task) => Some(PaneProject { task: id.clone(), repo: next_repo(task) }),
            None => self.pane_project.clone().filter(|p| p.task == *id),
        }
    }

    /// La session `left` a quitté le volet actif sans que l'utilisateur la ferme. L'écran de départ
    /// qui la remplace part de son projet, comme un brouillon ouvert à côté qui n'en a aucun. Un
    /// projet choisi à côté reste, comme celui d'un brouillon déjà écrit ou qui démarre.
    pub(super) fn draft_after(&mut self, left: PaneProject, cx: &mut Context<Self>) {
        let Some(slot) = self.draft_slot(self.active_pane()) else { return };
        let chosen = !self.draft_panes.is_empty() && self.draft_project(slot).is_some();
        if !chosen
            && !self.starting_draft_slots().contains(&slot)
            && !DraftsStore::global(cx).read(cx).occupied(slot.key())
        {
            self.assign_draft_project(slot, left.repo);
        }
    }

    pub fn pane_order(&self) -> Vec<usize> {
        if self.is_split() { order(self.panes.len(), &self.draft_panes) } else { vec![0] }
    }

    pub fn active_pane(&self) -> usize {
        self.active.min(self.pane_count() - 1)
    }

    pub(super) fn all_panes(&self) -> Vec<Pane> {
        read(&self.panes, &self.draft_panes)
    }

    pub(super) fn install_panes(&mut self, items: Vec<Pane>, focus: usize) {
        self.active = write(items, focus, &mut self.panes, &mut self.draft_panes);
        self.layout = self.layout.for_pane_count(self.pane_count());
        self.active = self.active_pane();
    }

    pub fn active_position(&self) -> usize {
        let active = self.active_pane();
        self.pane_order().iter().position(|&i| i == active).unwrap_or(0)
    }

    pub(super) fn restore_draft(&mut self, id: &str, slot: DraftSlot) {
        // Le volet de lancement peut avoir été déplacé, fermé ou remplacé entre-temps.
        let mut items = self.all_panes();
        if let Some(at) = items.iter().position(|p| matches!(p, Pane::Task(task) if task == id))
            && !self.keeps_draft(slot)
        {
            let focus = self.active_position();
            items[at] = Pane::Draft(slot);
            self.install_panes(items, focus);
        }
        self.drop_pane(id);
    }

    /// Les deux positions sont celles de l’aperçu, avant la permutation.
    pub fn move_pane(&mut self, from: usize, to: usize, layout: Layout, cx: &mut Context<Self>) {
        if self.view != View::Sessions || !self.is_split() || layout == Layout::One
            || from.max(to) >= self.pane_count() || (from == to && layout == self.layout)
        {
            return;
        }
        let mut items = self.all_panes();
        let focus = match self.active_position() {
            i if i == from => to,
            i if i == to => from,
            i => i,
        };
        items.swap(from, to);
        self.layout = layout;
        self.install_panes(items, focus);
        self.changed(cx);
    }

    pub fn swap_panes(&mut self, cx: &mut Context<Self>) {
        let from = self.active_position();
        self.move_pane(from, (from + 1) % self.pane_count(), self.layout, cx);
    }

    pub fn close_pane(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.is_split() {
            return;
        }
        let Some(at) = self.pane_order().iter().position(|&i| i == index) else { return };
        let mut items = self.all_panes();
        let focus = self.active_position();
        items.remove(at);
        if items.len() == 1 {
            self.layout = Layout::One;
        }
        self.install_panes(items, focus - usize::from(at < focus));
        self.changed(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persist::{Storage, set_storage};
    use serde_json::json;

    #[test]
    fn dev_ins_291_revalide_la_disposition_apres_dedoublonnage() {
        let parsed = |panes: &[&str]| parse_screen(&json!({"layout": "two-left", "panes": panes})).layout;
        assert_eq!(parsed(&["desk-un1", "desk-deux", "desk-deux"]), Some(Layout::Cols));
        assert_eq!(parsed(&["desk-un1", "desk-deux", "desk-trois"]), Some(Layout::TwoLeft));
        assert_eq!(parsed(&["desk-un1", "desk-deux", "desk-trois", "desk-quatre"]), Some(Layout::Grid));
    }

    #[gpui_kit::test]
    fn dev_ins_291_retrouve_les_trois_volets_dans_l_ordre_et_le_meme_actif(cx: &mut gpui_kit::TestAppContext) {
        let storage = Storage::memory();
        cx.update(|cx| set_storage(cx, storage.clone()));
        let saved = parse_screen(&json!({
            "layout": "two-left",
            "panes": ["desk-un1", "desk-deux"],
            "draftPanes": [{"at": 1, "slot": "primary"}]
        }));
        let layout = saved.layout.expect("disposition à trois volets");
        let store = cx.new(|_| AgentsStore::empty());
        store.update(cx, |s, cx| {
            s.view = View::Sessions;
            s.layout = Layout::Grid;
            s.panes = saved.panes.unwrap();
            s.draft_panes = saved.draft_panes;
            s.active = 1;
            s.set_layout(layout, cx);
        });
        assert_eq!(storage.get_json(SCREEN_KEY)["layout"], "two-left");
        let reopened = AgentsStore::from_storage(&storage);
        assert_eq!(reopened.layout, layout);
        assert_eq!(reopened.panes, ["desk-un1", "desk-deux"]);
        assert_eq!(reopened.pane_order(), [0, 2, 1]);
        assert_eq!(reopened.active_position(), 2);
        assert_eq!(reopened.draft_slot(2), Some(DraftSlot::Primary));

        let mut screen = reopened.screen();
        screen.retain_sessions(|id| id != "desk-un1");
        assert_eq!(screen.layout, Layout::Cols);
        assert_eq!(screen.panes[screen.active], "desk-deux");
        assert_eq!(screen.draft_panes[0].at, 0);

        store.update(cx, |s, cx| {
            s.set_layout(Layout::One, cx);
            assert_eq!(s.pane_count(), 1);
            s.set_layout(layout, cx);
            assert_eq!(s.pane_order(), [0, 2, 1]);
            assert_eq!(s.layout, layout);
            s.add_pane(cx);
            assert_eq!(s.pane_count(), 4);
            assert_eq!(s.layout, Layout::Grid);
            s.set_layout(layout, cx);
            assert_eq!(s.layout, Layout::Grid, "menu périmé à quatre volets");
            s.close_pane(s.active_pane(), cx);
            assert_eq!(s.layout, Layout::Grid);
            s.set_layout(layout, cx);
            s.close_pane(2, cx);
            assert_eq!(s.layout, Layout::Cols);
            assert_eq!(s.panes, ["desk-un1", "desk-deux"]);
            s.close_pane(1, cx);
            s.set_layout(layout, cx);
            assert_eq!(s.layout, Layout::One);
            assert_eq!(s.retained_pane_count(), 1, "menu périmé à un seul volet");
        });
    }
}
