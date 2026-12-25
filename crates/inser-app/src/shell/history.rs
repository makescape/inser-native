//! Historique de la fenêtre de l'éditeur ; celui des écrans Agents appartient à leur store. Une visite désigne une vue déjà ouverte, jamais un fichier à relire.

use gpui_kit::{Context, Focusable as _, Window};
use inser_editor::EditorHandle;
use inser_editor::model::{GroupId, Groups, TabKey};

use super::Shell;

const LIMIT: usize = 50;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Place {
    #[default]
    Empty,
    Tab(GroupId, TabKey),
    Settings,
}

impl Place {
    fn available(&self, groups: &Groups) -> bool {
        match self {
            Self::Empty => groups.active_tab().is_none(),
            // Le plus souvent il n'y a qu'un groupe. Son index évite de relire la liste
            // entière des onglets à chaque notification de l'éditeur.
            Self::Tab(id, key) if groups.groups.len() == 1 => groups.active == *id && groups.files.contains_key(key),
            Self::Tab(id, key) => groups.groups.get(id).is_some_and(|group| group.tabs.contains(key)),
            Self::Settings => true,
        }
    }
}

#[derive(Default)]
pub(super) struct EditorHistory {
    past: Vec<Place>,
    current: Place,
    future: Vec<Place>,
}

impl EditorHistory {
    /// Les notifications du store incluent la frappe et les déplacements du curseur.
    /// Seul un changement de vue entre dans l'historique.
    pub(super) fn observe(&mut self, groups: &Groups, settings: bool) -> bool {
        let here = if settings {
            Place::Settings
        } else if let Some(key) = groups.active_tab() {
            Place::Tab(groups.active, key.clone())
        } else {
            Place::Empty
        };
        let before = self.available();
        if self.current != here {
            let previous = std::mem::replace(&mut self.current, here);
            self.past.push(previous);
            if self.past.len() > LIMIT {
                self.past.remove(0);
            }
            self.future.clear();
        }
        // Un onglet fermé ne doit pas revenir dans le trajet si on le rouvre plus tard.
        for stack in [&mut self.past, &mut self.future] {
            stack.retain(|p| p.available(groups));
            while stack.last() == Some(&self.current) {
                stack.pop();
            }
        }
        self.available() != before
    }

    fn available(&self) -> (bool, bool) {
        (!self.past.is_empty(), !self.future.is_empty())
    }

    fn travel(&mut self, back: bool) -> Option<Place> {
        let (from, to) = if back { (&mut self.past, &mut self.future) } else { (&mut self.future, &mut self.past) };
        let next = from.pop()?;
        to.push(std::mem::replace(&mut self.current, next));
        Some(self.current.clone())
    }
}

impl Shell {
    pub(super) fn history_available(&self) -> (bool, bool) {
        self.editor_history.available()
    }

    pub(super) fn navigate(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let editor = EditorHandle::get(cx);
        self.editor_history.observe(&editor.read(cx).g, self.settings_open);
        let Some(place) = self.editor_history.travel(back) else { return };
        self.settings_open = place == Place::Settings;
        match place {
            // Le filtre et le défilement appartiennent à la page déjà montée.
            Place::Settings => window.focus(&self.slots.settings.read(cx).focus_handle(cx), cx),
            Place::Empty => self.focus_editor(window, cx),
            Place::Tab(group, key) => {
                editor.update(cx, |s, cx| {
                    if s.welcome_open {
                        s.hide_welcome(cx);
                    }
                    s.activate(group, &key, cx);
                });
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_editor::model::{DiffSide, Tab};
    use inser_ui::workspace::FileKey;

    fn visit(groups: &mut Groups, history: &mut EditorHistory, key: &TabKey) {
        groups.files.insert(key.clone(), Tab::new(key.clone()));
        groups.add_to_group(groups.active, key, true, None);
        history.observe(groups, false);
    }

    #[test]
    fn historique_par_vue_et_groupe_sans_reouvrir_les_onglets_fermes() {
        let mut history = EditorHistory::default();
        let mut groups = Groups::default();
        let file = FileKey::local("page.md");
        let text = TabKey::File(file.clone());
        let preview = TabKey::Preview(file.clone());
        let diff = TabKey::Diff(DiffSide::Index, file);
        let first = groups.active;
        visit(&mut groups, &mut history, &text);
        assert_eq!(history.available(), (false, false));
        visit(&mut groups, &mut history, &preview);
        visit(&mut groups, &mut history, &diff);
        visit(&mut groups, &mut history, &diff);
        let second = groups.split(first, inser_editor::layout::tree::Edge::Right, None).unwrap();
        history.observe(&groups, false);
        assert_eq!(history.travel(true), Some(Place::Tab(first, diff.clone())));
        groups.activate(first, &diff);
        history.observe(&groups, false);
        assert_eq!(history.travel(false), Some(Place::Tab(second, diff.clone())));
        groups.activate(second, &diff);
        groups.close_views(&[(first, preview), (first, diff)], true);
        history.observe(&groups, false);
        assert_eq!(history.travel(true), Some(Place::Tab(first, text.clone())));
        groups.activate(first, &text);
        history.observe(&groups, false);
        assert_eq!(history.available(), (false, true));
        history.observe(&groups, true);
        assert_eq!(history.available(), (true, false));
        assert_eq!(history.travel(true), Some(Place::Tab(first, text)));
        assert_eq!(history.travel(false), Some(Place::Settings));
        assert_eq!(history.travel(false), None);
    }

    #[test]
    fn reglages_depuis_accueil_et_historique_borne() {
        let mut history = EditorHistory::default();
        let groups = Groups::default();
        history.observe(&groups, true);
        assert_eq!(history.travel(true), Some(Place::Empty));
        assert_eq!(history.travel(true), None);
        for n in 0..100 {
            history.observe(&groups, n % 2 == 0);
        }
        assert_eq!(history.past.len(), LIMIT);
    }
}
