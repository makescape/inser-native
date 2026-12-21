//! Ordre des commandes de la palette et raccourci affiché, repris de
//! `commands/builtin.ts` : la palette les liste dans l'ordre d'enregistrement de l'app
//! d'origine, avec leur raccourci principal (`keybinding`, jamais `altKeybindings`).
//! Module pur.

/// Commandes de builtin.ts dans leur ordre, avec le raccourci affiché (formatKeybinding).
const BUILTIN: &[(&str, Option<&str>)] = &[
    ("workbench.commandPalette", Some("Ctrl+Maj+P")),
    ("workbench.quickOpen", Some("Ctrl+P")),
    ("file.openFolder", Some("Ctrl+O")),
    ("file.openLocalFolder", None),
    ("workspace.addFolder", None),
    ("workspace.openRecent", None),
    ("workspace.saveAs", None),
    ("workspace.close", None),
    ("workspace.export", None),
    ("workspace.import", None),
    ("file.save", Some("Ctrl+S")),
    ("editor.closeTab", Some("Ctrl+W")),
    ("editor.nextTab", Some("Ctrl+Tab")),
    ("editor.previousTab", Some("Ctrl+Maj+Tab")),
    ("editor.goToLine", Some("Ctrl+G")),
    ("view.toggleSidebar", Some("Ctrl+B")),
    ("view.toggleMode", Some("Ctrl+Maj+A")),
    ("agents.palette", Some("Ctrl+K")),
    ("agents.find", Some("Ctrl+F")),
    ("agents.tab1", Some("Ctrl+1")),
    ("agents.tab2", Some("Ctrl+2")),
    ("agents.tab3", Some("Ctrl+3")),
    ("agents.tab4", Some("Ctrl+4")),
    ("agents.tab5", Some("Ctrl+5")),
    ("agents.tab6", Some("Ctrl+6")),
    ("agents.tab7", Some("Ctrl+7")),
    ("agents.tab8", Some("Ctrl+8")),
    ("agents.tab9", Some("Ctrl+9")),
    ("agents.previousTurn", Some("Alt+PageUp")),
    ("agents.nextTurn", Some("Alt+PageDown")),
    ("view.explorer", Some("Ctrl+Maj+E")),
    ("view.search", Some("Ctrl+Maj+F")),
    ("workbench.openSettings", Some("Ctrl+,")),
    ("search.clear", None),
    ("view.splitRight", Some("Ctrl+\\")),
    ("view.splitDown", None),
    ("view.focusGroup1", Some("Ctrl+1")),
    ("view.focusGroup2", Some("Ctrl+2")),
    ("view.focusGroup3", Some("Ctrl+3")),
    ("view.focusGroup4", Some("Ctrl+4")),
    ("view.moveTabLeft", Some("Ctrl+K ←")),
    ("view.moveTabRight", Some("Ctrl+K →")),
    ("view.moveTabUp", Some("Ctrl+K ↑")),
    ("view.moveTabDown", Some("Ctrl+K ↓")),
    ("view.closeGroup", Some("Ctrl+K W")),
    ("markdown.openPreview", Some("Ctrl+Maj+V")),
    ("markdown.openPreviewToSide", Some("Ctrl+K V")),
    ("terminal.toggle", Some("Ctrl+`")),
    ("view.togglePanel", Some("Ctrl+J")),
    ("terminal.new", Some("Ctrl+Maj+`")),
    ("terminal.kill", None),
    ("view.git", Some("Ctrl+Maj+G")),
    ("git.refresh", None),
    ("git.commit", None),
    ("git.stageAll", None),
    ("git.unstageAll", None),
    ("git.pull", None),
    ("git.push", None),
    ("git.openChanges", None),
    ("git.init", None),
    ("editor.goToDefinition", Some("F12")),
    ("editor.findReferences", Some("Maj+F12")),
    ("editor.rename", Some("F2")),
    ("editor.formatDocument", Some("Maj+Alt+F")),
    ("lsp.restart", None),
    ("view.problems", Some("Ctrl+Maj+M")),
    ("view.remote", None),
    ("remote.connect", None),
    ("remote.openFolder", None),
    ("remote.addFolder", None),
    ("remote.reconnect", None),
    ("remote.disconnect", None),
];

/// Rang d'une commande : sa place dans builtin.ts, les inconnues ensuite.
pub fn rank(id: &str) -> usize {
    BUILTIN.iter().position(|(i, _)| *i == id).unwrap_or(BUILTIN.len())
}

/// Raccourci affiché d'une commande connue (`Some(None)` : aucun) ; `None` si inconnue.
pub fn shown_keybinding(id: &str) -> Option<Option<&'static str>> {
    BUILTIN.iter().find(|(i, _)| *i == id).map(|(_, k)| *k)
}

/// Trie `ids` (ordre d'enregistrement) dans l'ordre de builtin.ts ; tri stable, les
/// inconnues gardent leur ordre, à la fin.
pub fn sort_ids<T>(items: &mut [T], id: impl Fn(&T) -> &str) {
    items.sort_by_key(|item| rank(id(item)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordre_de_builtin_puis_les_inconnues() {
        let mut ids = vec!["zz.autre", "view.problems", "workbench.quickOpen", "aa.autre", "workbench.commandPalette"];
        sort_ids(&mut ids, |s| s);
        assert_eq!(ids, ["workbench.commandPalette", "workbench.quickOpen", "view.problems", "zz.autre", "aa.autre"]);
    }

    #[test]
    fn raccourci_principal_affiche() {
        assert_eq!(shown_keybinding("workbench.commandPalette"), Some(Some("Ctrl+Maj+P")));
        assert_eq!(shown_keybinding("view.closeGroup"), Some(Some("Ctrl+K W")));
        assert_eq!(shown_keybinding("file.openLocalFolder"), Some(None));
        assert_eq!(shown_keybinding("inconnue"), None);
    }
}
