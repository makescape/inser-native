//! L’ordre physique sert au dépôt. L’index logique continue de désigner une vraie
//! tâche dans `panes`, ou un brouillon après la dernière tâche.

use super::*;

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
        if self.layout == Layout::Grid && self.panes.len() + self.draft_panes.len() < 3 {
            self.layout = Layout::Cols;
        }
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

    pub fn set_draft_project(&mut self, slot: DraftSlot, repo: Option<String>, cx: &mut Context<Self>) {
        self.assign_draft_project(slot, repo);
        self.changed(cx);
    }

    pub(super) fn assign_draft_project(&mut self, slot: DraftSlot, repo: Option<String>) {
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
        if self.layout == Layout::Grid && self.pane_count() < 3 {
            self.layout = Layout::Cols;
        }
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
