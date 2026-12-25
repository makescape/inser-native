//! Codicons, les icônes de VS Code (Microsoft, CC BY 4.0 ; voir THIRD_PARTY_NOTICES.md), pour le
//! mode Editor. Les SVG sont embarqués (`assets/codicons/`) et peints dans la couleur du texte.

use gpui_kit::component::Icon;

macro_rules! codicons {
    ($($name:ident => $file:literal),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Codicon { $($name),* }

        impl Codicon {
            pub const ALL: &'static [Codicon] = &[$(Codicon::$name),*];

            pub fn svg(self) -> &'static [u8] {
                match self {
                    $(Codicon::$name => include_bytes!(concat!("../../../assets/codicons/", $file, ".svg"))),*
                }
            }
        }
    };
}

codicons! {
    Files => "files",
    Search => "search",
    SourceControl => "source-control",
    RemoteExplorer => "remote-explorer",
    SettingsGear => "settings-gear",
    ArrowLeft => "arrow-left",
    ArrowRight => "arrow-right",
    ArrowUp => "arrow-up",
    Home => "home",
    Loading => "loading",
    SidebarLeft => "layout-sidebar-left",
    SidebarLeftOff => "layout-sidebar-left-off",
    Panel => "layout-panel",
    PanelOff => "layout-panel-off",
    ChevronRight => "chevron-right",
    ChevronDown => "chevron-down",
    Close => "close",
    CircleFilled => "circle-filled",
    SplitHorizontal => "split-horizontal",
    Ellipsis => "ellipsis",
    Refresh => "refresh",
    CollapseAll => "collapse-all",
    Remote => "remote",
    Error => "error",
    Warning => "warning",
    FolderOpened => "folder-opened",
    Folder => "folder",
    GoToFile => "go-to-file",
    OpenPreview => "open-preview",
    Terminal => "terminal",
    Add => "add",
    Trash => "trash",
    CaseSensitive => "case-sensitive",
    WholeWord => "whole-word",
    Regex => "regex",
    GitBranch => "git-branch",
    Discard => "discard",
    Remove => "remove",
    ScreenFull => "screen-full",
    ScreenNormal => "screen-normal",
    RootFolder => "root-folder",
    RepoPull => "repo-pull",
    RepoPush => "repo-push",
    Diff => "diff",
    ListSelection => "list-selection",
    Json => "json",
    ClearAll => "clear-all",
    Vm => "vm",
    VmActive => "vm-active",
    DebugDisconnect => "debug-disconnect",
    Check => "check",
}

impl From<Codicon> for Icon {
    fn from(icon: Codicon) -> Self {
        Icon::default().data(icon.svg())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GPUI peint le masque du SVG : une icône vide ou sans tracé ne montrerait rien.
    #[test]
    fn chaque_codicon_est_un_svg_trace() {
        for icon in Codicon::ALL {
            let svg = std::str::from_utf8(icon.svg()).unwrap();
            assert!(svg.starts_with("<svg") && svg.contains("<path"), "{icon:?}");
        }
    }
}
