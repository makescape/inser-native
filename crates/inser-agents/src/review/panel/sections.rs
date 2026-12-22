//! Ordre et visibilité des sections de la fiche, communs aux fenêtres et aux sessions.

use gpui_kit::Context;
use inser_core::i18n::tr;
use serde::{Deserialize, Serialize};

use crate::persist::Storage;
use crate::toasts::{Tone, toast};

const KEY: &str = "inser.agents.sessionPanelSections";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Section {
    Environment,
    Changes,
    /// Pull request et serveurs locaux, seulement s’il y en a.
    Links,
    Results,
    Actions,
    Library,
    Session,
    Activity,
    Usage,
    Reply,
}

/// Par défaut, seulement ce que le fil et le compositeur ne montrent pas déjà.
const DEFAULTS: &[(Section, bool)] = &[
    (Section::Environment, true),
    (Section::Changes, true),
    (Section::Links, true),
    (Section::Results, true),
    (Section::Actions, false),
    (Section::Library, false),
    (Section::Session, false),
    (Section::Activity, false),
    (Section::Usage, false),
    (Section::Reply, false),
];

impl Section {
    pub fn label(self) -> &'static str {
        match self {
            Self::Results => tr("Results", "Résultats"),
            Self::Links => tr("Pull requests and servers", "Pull requests et serveurs"),
            Self::Actions => tr("Actions", "Actions"),
            Self::Library => tr("Library", "Bibliothèque"),
            Self::Changes => tr("Changes", "Changements"),
            Self::Session => tr("Session", "Session"),
            Self::Environment => tr("Environment", "Environnement"),
            Self::Activity => tr("Activity", "Activité"),
            Self::Usage => tr("Account usage", "Quota du compte"),
            Self::Reply => tr("Last reply", "Dernière réponse"),
        }
    }
}

#[derive(Clone, Copy)]
pub enum SectionEdit {
    Toggle(Section),
    Up(Section),
    Down(Section),
    Reset,
}

pub struct PanelSections {
    storage: Storage,
    items: Vec<(Section, bool)>,
}

impl PanelSections {
    pub(super) fn load(storage: Storage) -> Self {
        let mut items = Vec::new();
        // Une entrée invalide ou un doublon ne doit pas faire perdre les autres choix.
        if let serde_json::Value::Array(entries) = storage.get_json(KEY) {
            for entry in entries {
                if let Ok((id, shown)) = serde_json::from_value::<(Section, bool)>(entry)
                    && !items.iter().any(|&(other, _)| other == id)
                {
                    items.push((id, shown));
                }
            }
        }
        for &(id, shown) in DEFAULTS {
            if !items.iter().any(|&(other, _)| other == id) {
                items.push((id, shown));
            }
        }
        Self { storage, items }
    }

    pub fn items(&self) -> &[(Section, bool)] {
        &self.items
    }

    pub fn edit(&mut self, edit: SectionEdit, cx: &mut Context<Self>) {
        use SectionEdit::*;
        let mut next = self.items.clone();
        match edit {
            Reset => next = DEFAULTS.to_vec(),
            Toggle(section) | Up(section) | Down(section) => {
                let Some(i) = next.iter().position(|&(id, _)| id == section) else { return };
                match edit {
                    Toggle(_) => next[i].1 = !next[i].1,
                    Up(_) if i > 0 => next.swap(i, i - 1),
                    Down(_) if i + 1 < next.len() => next.swap(i, i + 1),
                    _ => return,
                }
            }
        }
        if next == self.items {
            return;
        }
        if self.storage.set_json(KEY, &next).is_err() {
            toast(
                cx,
                tr("Could not save the panel sections.", "Impossible d’enregistrer les sections de la fiche."),
                Tone::Warning,
                Default::default(),
            );
            return;
        }
        self.items = next;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::panel::SessionPanel;
    use gpui_kit::TestAppContext;

    #[gpui_kit::test]
    fn les_sections_suivent_les_fenetres_et_resistent_aux_preferences_incompletes(cx: &mut TestAppContext) {
        let storage = Storage::memory();
        storage.set(KEY, r#"[["activity",false],["unknown",true],["activity",true],["changes",1]]"#).unwrap();
        cx.update(|cx| crate::persist::set_storage(cx, storage.clone()));
        let panel = cx.update(SessionPanel::global);
        let other = cx.update(SessionPanel::secondary);
        let sections = panel.read_with(cx, |p, _| p.sections.clone());
        assert_eq!(other.read_with(cx, |p, _| p.sections.clone()), sections);
        sections.update(cx, |prefs, cx| {
            assert_eq!(prefs.items.len(), DEFAULTS.len());
            assert_eq!(prefs.items[0], (Section::Activity, false));
            prefs.edit(SectionEdit::Toggle(Section::Activity), cx);
            prefs.edit(SectionEdit::Down(Section::Activity), cx);
            prefs.edit(SectionEdit::Up(Section::Results), cx);
            prefs.edit(SectionEdit::Down(Section::Reply), cx);
            assert_eq!(prefs.items[1], (Section::Activity, true));
            assert_eq!(PanelSections::load(storage.clone()).items, prefs.items);
            storage.set_failing(Some("disque plein"));
            prefs.edit(SectionEdit::Reset, cx);
            assert_eq!(prefs.items[1], (Section::Activity, true));
            storage.set_failing(None);
            prefs.edit(SectionEdit::Reset, cx);
            assert_eq!(PanelSections::load(storage.clone()).items, DEFAULTS);
        });
    }
}
