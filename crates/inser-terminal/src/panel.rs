//! Panneau des terminaux (features/terminal/TerminalPanel.tsx) : onglets, nouveau terminal
//! (dans le dossier du fichier actif ou un dossier choisi), fermeture, et le terminal actif.
//! Les terminaux restent en mémoire quand on change d'onglet ou qu'on masque le panneau.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Anchor, AnyElement, App, AppContext, Context, Entity, FocusHandle, Global, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    WeakEntity, Window, anchored, canvas, deferred, div, px,
};
use gpui_kit::component::{Icon, Sizable};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};
use inser_ui::vscode::{self, Codicon};
use inser_ui::primitives::{IconButton, Lucide, floating};
use inser_ui::workspace::{
    FileKey, Folder, FolderEvent, FolderId, FolderStatus, LOCAL_MACHINE, SessionTerminal, WorkspaceEvent, WorkspaceHandle,
};

use crate::store::{self, TerminalTab};
use crate::target::{TerminalRoot, terminal_folder};
use crate::view::{SpawnTarget, TerminalView, TerminalViewEvent};

/// Le panneau de l'application, pour les actions globales (`NewTerminal`…).
pub(crate) struct PanelHandle(pub WeakEntity<TerminalPanel>);

impl Global for PanelHandle {}

/// Une racine montée vue par le terminal.
struct Mounted<'a>(&'a Folder);

impl TerminalRoot for Mounted<'_> {
    fn machine(&self) -> &str {
        &self.0.root.machine
    }
    fn path(&self) -> &str {
        &self.0.root.path
    }
}

/// Libellé d'un hôte distant : l'alias choisi, sinon `utilisateur@hôte` (stores/workspace.ts).
fn remote_label(folder: &Folder) -> Option<String> {
    let r = folder.remote.as_ref()?;
    Some(if r.alias.contains('@') || r.alias == r.host { format!("{}@{}", r.user, r.host) } else { r.alias.clone() })
}

pub struct TerminalPanel {
    tabs: Vec<TerminalTab>,
    views: HashMap<u64, Entity<TerminalView>>,
    active: Option<u64>,
    next_key: u64,
    /// Menu « Nouveau terminal dans » ouvert.
    folder_menu: bool,
    /// La bande d'onglets est dessinée dans le panneau (sinon dans l'en-tête de la coquille).
    embedded_strip: bool,
    /// Dernier terminal fermé : pas de terminal recréé d'office tant que le panneau reste affiché.
    suppress_auto: bool,
    auto_pending: bool,
    last_paint: std::rc::Rc<std::cell::Cell<Option<Instant>>>,
    subscriptions: HashMap<u64, Subscription>,
    /// Racine de chaque terminal (machine et chemin) : retrouve son dossier renuméroté.
    roots: HashMap<u64, FileKey>,
    /// Terminaux de la session restaurée dont la racine n'est pas encore montée, avec leur rang.
    pending: Vec<(usize, SessionTerminal)>,
    /// Rang enregistré des terminaux restaurés (sessionState.ts : `terminalRanks`).
    rank: HashMap<u64, usize>,
    /// Restauration en cours : la session n'est enregistrée qu'à la fin.
    restoring: bool,
    /// Focus de la liste des onglets (porté par l'onglet actif) : flèches, Entrée, Suppr.
    tabs_focus: FocusHandle,
    _workspace: Subscription,
    _folders: Subscription,
}

impl TerminalPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let workspace = WorkspaceHandle::get(cx);
        let sub = cx.subscribe_in(&workspace, window, |this, _, event, window, cx| match event {
            WorkspaceEvent::FoldersChanged => this.folders_changed(window, cx),
            WorkspaceEvent::TerminalsRestored => this.restore(window, cx),
            _ => {}
        });
        let folders = cx.subscribe_in(&workspace, window, |this, _, event: &FolderEvent, window, cx| match event {
            FolderEvent::Mounted(folder) => this.reopen_pending(Some(folder.id), window, cx),
            FolderEvent::Renumbered { from, to } => this.renumber(*from, *to, cx),
            FolderEvent::Unmounted { .. } => {}
        });
        // Session restaurée avant la création du panneau : ses terminaux sont rouverts ensuite.
        if !workspace.read(cx).terminals.is_empty() {
            cx.defer_in(window, |this, window, cx| this.restore(window, cx));
        }
        let weak = cx.entity().downgrade();
        cx.set_global(PanelHandle(weak));
        Self {
            tabs: Vec::new(),
            views: HashMap::new(),
            active: None,
            next_key: 0,
            folder_menu: false,
            embedded_strip: true,
            suppress_auto: false,
            auto_pending: false,
            last_paint: Default::default(),
            subscriptions: HashMap::new(),
            roots: HashMap::new(),
            pending: Vec::new(),
            rank: HashMap::new(),
            restoring: false,
            tabs_focus: cx.focus_handle().tab_stop(true),
            _workspace: sub,
            _folders: folders,
        }
    }

    /// La coquille place la bande d'onglets dans son propre en-tête (`TerminalTabs`).
    pub fn set_embedded_strip(&mut self, embedded: bool, cx: &mut Context<Self>) {
        self.embedded_strip = embedded;
        cx.notify();
    }

    pub fn tabs(&self) -> &[TerminalTab] {
        &self.tabs
    }

    pub fn active(&self) -> Option<u64> {
        self.active
    }

    pub fn active_view(&self) -> Option<Entity<TerminalView>> {
        self.active.and_then(|k| self.views.get(&k).cloned())
    }

    /// Racine d'un nouveau terminal : `folder` s'il est monté, sinon celle du fichier actif,
    /// sinon la première montée (AC-4.5).
    fn resolve(folder: Option<FolderId>, cwd: Option<String>, cx: &App) -> Option<(SpawnTarget, String)> {
        let ws = WorkspaceHandle::get(cx).read(cx);
        let pick = |f: &Folder| {
            (
                SpawnTarget {
                    machine: f.root.machine.clone(),
                    cwd: Some(cwd.clone().unwrap_or_else(|| f.root.path.clone())),
                    folder_id: Some(f.id),
                },
                f.name.clone(),
            )
        };
        if let Some(f) = folder.and_then(|id| ws.folders.iter().find(|f| f.id == id))
            && f.status == FolderStatus::Mounted {
                return Some(pick(f));
            }
        let mounted: Vec<Mounted> = ws.folders.iter().filter(|f| f.status == FolderStatus::Mounted).map(Mounted).collect();
        terminal_folder(&mounted, ws.active_file.as_ref()).map(|m| pick(m.0))
    }

    /// Crée un terminal et en fait l'onglet actif ; son shell part à son premier affichage.
    pub fn create(&mut self, folder: Option<FolderId>, cwd: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> u64 {
        let resolved = Self::resolve(folder, cwd, cx);
        self.next_key += 1;
        let key = self.next_key;
        let (target, label) = match resolved {
            Some((target, label)) => (target, Some(label)),
            None => (SpawnTarget { machine: LOCAL_MACHINE.into(), cwd: None, folder_id: None }, None),
        };
        let folder = target.folder_id.zip(label);
        if let Some(root) = target.folder_id.and_then(|id| {
            WorkspaceHandle::get(cx).read(cx).folders.iter().find(|f| f.id == id).map(|f| f.root.clone())
        }) {
            self.roots.insert(key, root);
        }
        let view = cx.new(|cx| TerminalView::new(target, window, cx));
        let sub = cx.subscribe_in(&view, window, move |this, _, event, window, cx| this.on_view_event(key, event, window, cx));
        self.subscriptions.insert(key, sub);
        self.views.insert(key, view);
        self.tabs.push(TerminalTab::new(key, folder));
        self.active = Some(key);
        self.suppress_auto = false;
        self.sync_session(cx);
        cx.notify();
        key
    }

    /// Nouveau terminal focalisé : dans `folder`, sinon dans le dossier du fichier actif.
    pub fn new_terminal(&mut self, folder: Option<FolderId>, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.create(folder, None, window, cx);
        self.focus_tab(key, window, cx);
    }

    /// Rouvre un terminal dans `cwd`, sur la machine de la racine `folder` (restauration
    /// de session, AC-2.9). La racine doit être montée.
    pub fn reopen(&mut self, folder: FolderId, cwd: String, window: &mut Window, cx: &mut Context<Self>) -> Option<u64> {
        let mounted = WorkspaceHandle::get(cx)
            .read(cx)
            .folders
            .iter()
            .any(|f| f.id == folder && f.status == FolderStatus::Mounted);
        mounted.then(|| self.create(Some(folder), Some(cwd), window, cx))
    }

    /// Terminaux à rouvrir à la prochaine session (AC-2.9) : racine et dossier de départ.
    /// Un terminal arrêté par la perte de sa racine en fait partie ; un shell terminé, non.
    pub fn snapshot(&self, cx: &App) -> Vec<(FolderId, String)> {
        self.open_terminals(cx).into_iter().map(|(_, t)| (t.folder, t.cwd)).collect()
    }

    /// Terminaux ouverts à rouvrir, dans l'ordre des onglets, avec leur rang s'ils ont été restaurés.
    fn open_terminals(&self, cx: &App) -> Vec<(Option<usize>, SessionTerminal)> {
        self.tabs
            .iter()
            .filter_map(|t| {
                let view = self.views.get(&t.key)?.read(cx);
                let target = view.target();
                if view.is_exited() && !view.is_suspended() {
                    return None;
                }
                let terminal = SessionTerminal { folder: target.folder_id?, cwd: target.cwd.clone()? };
                Some((self.rank.get(&t.key).copied(), terminal))
            })
            .collect()
    }

    /// Liste des terminaux de la session : les ouverts, et ceux d'une session restaurée qui
    /// attendent le montage de leur racine tant que leur dossier est dans le workspace, à
    /// leur rang enregistré. Chaque terminal y figure une fois : l'éditeur l'enregistre telle quelle.
    fn session_terminals(&self, cx: &App) -> Vec<SessionTerminal> {
        let folders: Vec<FolderId> = WorkspaceHandle::get(cx).read(cx).folders.iter().map(|f| f.id).collect();
        let pending = self.pending.iter().filter(|(_, t)| folders.contains(&t.folder)).cloned().collect();
        store::session_order(self.open_terminals(cx), pending)
    }

    /// Enregistre les terminaux dans le workspace (`set_terminals`) : l'éditeur garde la
    /// session. La liste est calculée au moment de l'écrire : jamais un état dépassé.
    fn sync_session(&self, cx: &mut Context<Self>) {
        if self.restoring {
            return;
        }
        let panel = cx.entity().downgrade();
        cx.defer(move |cx| {
            let Some(panel) = panel.upgrade() else { return };
            if panel.read(cx).restoring {
                return;
            }
            let list = panel.read(cx).session_terminals(cx);
            WorkspaceHandle::get(cx).update(cx, |w, cx| w.set_terminals(list, cx));
        });
    }

    /// Session restaurée (`TerminalsRestored`) : ses terminaux rouvrent dans leur racine,
    /// maintenant si elle est montée, sinon à son montage (session.ts : `applyFolder`).
    fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let terminals = WorkspaceHandle::get(cx).read(cx).terminals.clone();
        self.rank.clear();
        self.pending = terminals.into_iter().enumerate().collect();
        self.reopen_pending(None, window, cx);
    }

    /// Rouvre les terminaux en attente dont la racine (`only`, sinon toutes) est montée.
    fn reopen_pending(&mut self, only: Option<FolderId>, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_empty() {
            return;
        }
        let folders: Vec<Folder> = WorkspaceHandle::get(cx).read(cx).folders.clone();
        let mut rest = Vec::new();
        let mut opened = false;
        self.restoring = true;
        for (rank, t) in std::mem::take(&mut self.pending) {
            if only.is_some_and(|id| id != t.folder) {
                rest.push((rank, t));
                continue;
            }
            match folders.iter().find(|f| f.id == t.folder) {
                Some(f) if f.status == FolderStatus::Mounted => {
                    let cwd = store::restore_cwd(&f.root.path, &t.cwd);
                    let key = self.create(Some(f.id), Some(cwd), window, cx);
                    self.rank.insert(key, rank);
                    opened = true;
                }
                Some(_) => rest.push((rank, t)),
                // Dossier retiré entre-temps : son terminal est oublié.
                None => {}
            }
        }
        self.pending = rest;
        self.restoring = false;
        if opened {
            let keys: Vec<u64> = self.tabs.iter().map(|t| t.key).collect();
            let order = store::order_restored(&keys, &self.rank);
            let mut by_key: HashMap<u64, TerminalTab> = self.tabs.drain(..).map(|t| (t.key, t)).collect();
            self.tabs = order.into_iter().filter_map(|k| by_key.remove(&k)).collect();
        }
        self.sync_session(cx);
        cx.notify();
    }

    /// Une racine change d'id (`FolderEvent::Renumbered`) : ses terminaux la suivent.
    fn renumber(&mut self, from: FolderId, to: FolderId, cx: &mut Context<Self>) {
        for tab in self.tabs.iter_mut().filter(|t| t.folder_id == Some(from)) {
            tab.folder_id = Some(to);
            if let Some(view) = self.views.get(&tab.key) {
                view.update(cx, |v, _| v.set_folder_id(Some(to)));
            }
        }
        for (_, t) in self.pending.iter_mut().filter(|(_, t)| t.folder == from) {
            t.folder = to;
        }
        self.sync_session(cx);
        cx.notify();
    }

    pub fn activate(&mut self, key: u64, cx: &mut Context<Self>) {
        if self.views.contains_key(&key) {
            self.active = Some(key);
            cx.notify();
        }
    }

    pub fn focus_tab(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.activate(key, cx);
        if let Some(view) = self.views.get(&key) {
            view.update(cx, |v, cx| v.focus(window, cx));
        }
    }

    pub fn focus_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.active {
            self.focus_tab(key, window, cx);
        }
    }

    /// Ferme l'onglet et tue son shell.
    pub fn close(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.views.remove(&key) else {
            return;
        };
        let was_visible = view.read(cx).last_painted().is_some_and(|t| t.elapsed() < Duration::from_secs(2));
        let had_focus = view.read(cx).is_focused(window);
        view.update(cx, |v, cx| v.kill(cx));
        self.subscriptions.remove(&key);
        self.roots.remove(&key);
        self.rank.remove(&key);
        self.active = store::next_active(&self.tabs, self.active, key);
        self.tabs.retain(|t| t.key != key);
        if self.tabs.is_empty() {
            // Dernier terminal fermé : le panneau se masque.
            self.suppress_auto = true;
            if was_visible || had_focus {
                window.dispatch_action(Box::new(inser_ui::actions::ToggleBottomPanel), cx);
            }
        } else if had_focus {
            self.focus_active(window, cx);
        }
        self.sync_session(cx);
        cx.notify();
    }

    pub fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.active {
            self.close(key, window, cx);
        }
    }

    fn on_view_event(&mut self, key: u64, event: &TerminalViewEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.key == key) else {
            return;
        };
        match event {
            TerminalViewEvent::Started { shell } => tab.shell = Some(shell.clone()),
            TerminalViewEvent::Exited { code } => {
                tab.exited = true;
                tab.exit_code = *code;
            }
            TerminalViewEvent::Restarted => {
                tab.exited = false;
                tab.exit_code = None;
                tab.shell = None;
            }
            TerminalViewEvent::CloseRequested => {
                self.close(key, window, cx);
                return;
            }
        }
        self.sync_session(cx);
        cx.notify();
    }

    /// Racine retirée : ses terminaux se ferment ; hors ligne ou introuvable : ils s'arrêtent
    /// mais leur onglet reste (sortie lisible) ; remontée : un shell neuf repart.
    fn folders_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folders: Vec<Folder> = WorkspaceHandle::get(cx).read(cx).folders.clone();
        let mut to_close = Vec::new();
        let mut renumbered = Vec::new();
        for tab in &self.tabs {
            let Some(folder_id) = tab.folder_id else { continue };
            let Some(view) = self.views.get(&tab.key).cloned() else { continue };
            let found = folders.iter().find(|f| f.id == folder_id).or_else(|| {
                // Id disparu mais même racine : dossier renuméroté (l'événement suit).
                let root = self.roots.get(&tab.key)?;
                let twin = folders.iter().find(|f| &f.root == root)?;
                renumbered.push((folder_id, twin.id));
                Some(twin)
            });
            match found {
                None => to_close.push(tab.key),
                Some(f) => match f.status {
                    FolderStatus::Offline => view.update(cx, |v, cx| v.suspend(false, cx)),
                    FolderStatus::Missing => view.update(cx, |v, cx| v.suspend(true, cx)),
                    FolderStatus::Mounted => {
                        let machine = f.root.machine.clone();
                        view.update(cx, |v, cx| v.resume(machine, cx));
                    }
                    FolderStatus::Mounting => {}
                },
            }
        }
        renumbered.dedup();
        for (from, to) in renumbered {
            self.renumber(from, to, cx);
        }
        for key in to_close {
            self.close(key, window, cx);
        }
        self.sync_session(cx);
        cx.notify();
    }

    /// Clavier de la liste des onglets (TerminalPanel.tsx : `onTabKey`) : flèches gauche et
    /// droite pour l'onglet voisin, Entrée ou Espace pour focaliser le terminal, Suppr pour le fermer.
    fn on_tab_key(&mut self, key: u64, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        if k.modifiers.control || k.modifiers.alt || k.modifiers.platform {
            return;
        }
        match k.key.as_str() {
            // La liste de l'éditeur est verticale, la bande horizontale.
            "left" | "right" | "up" | "down" => {
                let step = if matches!(k.key.as_str(), "left" | "up") { -1 } else { 1 };
                if let Some(next) = store::neighbor(&self.tabs, key, step) {
                    self.activate(next, cx);
                    // L'onglet actif porte le focus de la liste.
                    window.focus(&self.tabs_focus, cx);
                }
            }
            "enter" | "space" => self.focus_tab(key, window, cx),
            "delete" => {
                self.close(key, window, cx);
                if !self.tabs.is_empty() {
                    window.focus(&self.tabs_focus, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    // --- Rendu ----------------------------------------------------------------------------

    fn render_tab(&self, tab: &TerminalTab, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let key = tab.key;
        let active = self.active == Some(key);
        let label = store::tab_label(&self.tabs, tab);
        let title = if tab.exited { tr_format!("{label} (exited)", "{label} (terminé)") } else { label.clone() };
        let group = SharedString::from(format!("terminal-tab-{key}"));
        let close_tip = tr("Close terminal", "Fermer le terminal");
        div()
            .id(("terminal-tab", key))
            .role(gpui_kit::Role::Tab)
            .aria_label(label.clone())
            .aria_description(title.clone())
            .aria_selected(active)
            .group(group.clone())
            .when(active, |d| {
                d.track_focus(&self.tabs_focus)
                    .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| this.on_tab_key(key, e, window, cx)))
                    .focus(move |s| s.border_color(t.accent))
            })
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.0))
            .h(px(24.0))
            .pl(px(8.0))
            .pr(px(2.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .text_role(typography::TAB, cx)
            .map(|d| {
                if active {
                    d.bg(t.panel_active).text_color(t.fg)
                } else {
                    d.text_color(t.fg_muted).hover(move |s| s.bg(t.panel_hover).text_color(t.fg))
                }
            })
            .tooltip(move |window, cx| inser_ui::primitives::tooltip(title.clone(), window, cx))
            .on_click(cx.listener(move |this, _, window, cx| this.focus_tab(key, window, cx)))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    this.close(key, window, cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .max_w(px(160.0))
                    .truncate()
                    .when(tab.exited, |d| d.text_color(t.fg_faint))
                    .child(SharedString::from(label.clone())),
            )
            .child(
                div()
                    .id(("terminal-tab-close", key))
                    .role(gpui_kit::Role::Button)
                    .aria_label(close_tip)
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(20.0))
                    .rounded(px(4.0))
                    .text_color(t.fg_muted)
                    .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                    .when(!active, |d| d.opacity(0.0).group_hover(group, |s| s.opacity(1.0)))
                    .tooltip(move |window, cx| inser_ui::primitives::tooltip(close_tip, window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close(key, window, cx);
                    }))
                    .child(Icon::new(Lucide::X).with_size(px(12.0))),
            )
            .into_any_element()
    }

    /// Menu « Nouveau terminal dans », quand le workspace a plusieurs dossiers montés.
    fn render_folder_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let mounted: Vec<Folder> = WorkspaceHandle::get(cx)
            .read(cx)
            .folders
            .iter()
            .filter(|f| f.status == FolderStatus::Mounted)
            .cloned()
            .collect();
        if mounted.len() < 2 {
            return None;
        }
        let open = self.folder_menu;
        let menu_tip = tr("New terminal in folder…", "Nouveau terminal dans un dossier…");
        let menu_title = tr("New terminal in", "Nouveau terminal dans");
        let trigger = div()
            .id("terminal-folder-menu")
            .role(gpui_kit::Role::Button)
            .aria_label(menu_tip)
            .aria_expanded(open)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .ml(px(-2.0))
            .h(px(28.0))
            .w(px(16.0))
            .rounded(px(6.0))
            .map(|d| {
                if open {
                    d.bg(t.panel_active).text_color(t.fg)
                } else {
                    d.text_color(t.fg_muted).hover(move |s| s.bg(t.panel_hover).text_color(t.fg))
                }
            })
            .tooltip(move |window, cx| inser_ui::primitives::tooltip(menu_tip, window, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                this.folder_menu = !this.folder_menu;
                cx.notify();
            }))
            .child(Icon::new(Lucide::ChevronDown).with_size(px(12.0)));
        let menu = open.then(|| {
            let items = mounted.into_iter().map(|folder| {
                let id = folder.id;
                let remote = remote_label(&folder);
                let path = SharedString::from(folder.root.path.clone());
                // Nom accessible : le texte de la ligne (dossier, puis hôte distant).
                let name = match &remote {
                    Some(r) => format!("{} {r}", folder.name),
                    None => folder.name.clone(),
                };
                div()
                    .id(("terminal-folder", id))
                    .role(gpui_kit::Role::MenuItem)
                    .aria_label(name)
                    .mx(px(4.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(6.0))
                    .text_role(typography::MENU_ITEM, cx)
                    .text_color(t.fg)
                    .hover(move |s| s.bg(t.chrome_hover))
                    .tooltip(move |window, cx| inser_ui::primitives::tooltip(path.clone(), window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.folder_menu = false;
                        this.new_terminal(Some(id), window, cx);
                    }))
                    .child(div().min_w_0().truncate().child(SharedString::from(folder.name.clone())))
                    .when_some(remote, |d, r| {
                        d.child(div().ml_auto().flex_none().text_role(typography::CAPTION, cx).text_color(t.fg_faint).child(SharedString::from(r)))
                    })
            });
            div().absolute().top_full().right_0().child(deferred(
                anchored().anchor(Anchor::TopRight).snap_to_window().child(
                    floating(cx)
                        .id("terminal-folder-popup")
                        .role(gpui_kit::Role::Menu)
                        .aria_label(menu_title)
                        .occlude()
                        .mt(px(4.0))
                        .min_w(px(224.0))
                        .max_w(px(320.0))
                        .py(px(4.0))
                        .flex()
                        .flex_col()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.folder_menu = false;
                            cx.notify();
                        }))
                        .child(
                            div()
                                .px(px(14.0))
                                .pt(px(4.0))
                                .pb(px(6.0))
                                .text_role(typography::MENU_GROUP_LABEL, cx)
                                .text_color(t.fg_muted)
                                .child(menu_title),
                        )
                        .children(items),
                ),
            ))
        });
        Some(div().relative().child(trigger).children(menu).into_any_element())
    }

    /// La liste verticale des terminaux, à droite du panneau du bas.
    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let rows: Vec<AnyElement> = self
            .tabs
            .iter()
            .map(|tab| {
                let key = tab.key;
                let active = self.active == Some(key);
                let label = store::tab_label(&self.tabs, tab);
                let title = if tab.exited { tr_format!("{label} (exited)", "{label} (terminé)") } else { label.clone() };
                let group = SharedString::from(format!("terminal-row-{key}"));
                let close_tip = tr("Close terminal", "Fermer le terminal");
                div()
                    .id(("terminal-tab", key))
                    .role(gpui_kit::Role::Tab)
                    .aria_label(label.clone())
                    .aria_description(title.clone())
                    .aria_selected(active)
                    .group(group.clone())
                    .when(active, |d| {
                        d.track_focus(&self.tabs_focus)
                            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| this.on_tab_key(key, e, window, cx)))
                            .focus(move |s| s.border_color(t.accent))
                    })
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(vscode::ROW))
                    .pl(px(8.0))
                    .pr(px(2.0))
                    .rounded(px(vscode::RADIUS_SMALL))
                    .border_1()
                    .border_color(gpui_kit::transparent_black())
                    .text_role(typography::TAB, cx)
                    .text_color(if tab.exited { t.fg_faint } else { t.fg })
                    .map(|d| if active { d.bg(t.panel_active) } else { d.hover(move |s| s.bg(t.panel_hover)) })
                    .tooltip(move |window, cx| inser_ui::primitives::tooltip(title.clone(), window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| this.focus_tab(key, window, cx)))
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            this.close(key, window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(Icon::from(Codicon::Terminal).with_size(px(16.0)).flex_none())
                    .child(div().flex_1().min_w_0().truncate().child(SharedString::from(label)))
                    .child(
                        div().opacity(0.0).group_hover(group, |s| s.opacity(1.0)).child(
                            IconButton::new(("terminal-tab-close", key), Codicon::Trash, close_tip)
                                .size(18.0)
                                .icon_size(14.0)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.close(key, window, cx);
                                })),
                        ),
                    )
                    .into_any_element()
            })
            .collect();
        div()
            .id("terminal-list")
            .role(gpui_kit::Role::TabList)
            .aria_label(tr("Terminals", "Terminaux"))
            .flex()
            .flex_none()
            .flex_col()
            .w(px(160.0))
            .h_full()
            .p(px(4.0))
            .border_l_1()
            .border_color(t.hairline)
            .overflow_y_scroll()
            .children(rows)
            .into_any_element()
    }

    /// Actions du terminal dans l'en-tête du panneau du bas de l'éditeur : le terminal s'il est seul,
    /// nouveau, dossier, fermer.
    pub fn render_actions(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let only = match self.tabs.as_slice() {
            [tab] => Some((tab.key, SharedString::from(store::tab_label(&self.tabs, tab)))),
            _ => None,
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.0))
            .when_some(only, |d, (key, label)| {
                d.child(
                    div()
                        .id(("terminal-tab", key))
                        .role(gpui_kit::Role::Button)
                        .aria_label(label.clone())
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .h(px(22.0))
                        .max_w(px(200.0))
                        .px(px(4.0))
                        .rounded(px(vscode::RADIUS_SMALL))
                        .text_role(typography::BUTTON_SM, cx)
                        .text_color(t.fg)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.chrome_hover))
                        .child(Icon::from(Codicon::Terminal).with_size(px(16.0)).flex_none())
                        .child(div().min_w_0().truncate().child(label))
                        .on_click(cx.listener(move |this, _, window, cx| this.focus_tab(key, window, cx))),
                )
            })
            .child(
                vscode::action("terminal-new", Codicon::Add, tr("New terminal", "Nouveau terminal"))
                    .shortcut(tr("Ctrl+Shift+`", "Ctrl+Maj+`"))
                    .on_click(cx.listener(|this, _, window, cx| this.new_terminal(None, window, cx))),
            )
            .children(self.render_folder_menu(cx))
            .child(
                vscode::action("terminal-kill", Codicon::Trash, tr("Close active terminal", "Fermer le terminal actif"))
                    .disabled(self.active.is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.close_active(window, cx))),
            )
            .into_any_element()
    }

    /// Bande des onglets et boutons (nouveau, dossier, fermer) : dans l'en-tête du panneau du bas.
    pub fn render_strip(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let tabs: Vec<AnyElement> = self.tabs.clone().iter().map(|tab| self.render_tab(tab, cx)).collect();
        let none = self.active.is_none();
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .id("terminal-tabs")
                    .role(gpui_kit::Role::TabList)
                    .aria_label(tr("Terminals", "Terminaux"))
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(4.0))
                    .overflow_x_scroll()
                    .children(tabs),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.0))
                    .child(
                        IconButton::new("terminal-new", Lucide::Plus, tr("New terminal", "Nouveau terminal"))
                            .shortcut(tr("Ctrl+Shift+`", "Ctrl+Maj+`"))
                            .on_click(cx.listener(|this, _, window, cx| this.new_terminal(None, window, cx))),
                    )
                    .children(self.render_folder_menu(cx))
                    .child(
                        IconButton::new("terminal-kill", Lucide::Trash, tr("Close active terminal", "Fermer le terminal actif"))
                            .disabled(none)
                            .on_click(cx.listener(|this, _, window, cx| this.close_active(window, cx))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for TerminalPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        // Panneau réaffiché sans terminal : on en ouvre un (comme « Afficher le terminal »).
        let hidden_before = self.last_paint.get().is_none_or(|p| p.elapsed() > Duration::from_millis(300));
        if hidden_before {
            self.suppress_auto = false;
        }
        if self.tabs.is_empty() && !self.suppress_auto && !self.auto_pending {
            self.auto_pending = true;
            cx.defer_in(window, |this, window, cx| {
                this.auto_pending = false;
                if this.tabs.is_empty() {
                    this.new_terminal(None, window, cx);
                }
            });
        }
        let last_paint = self.last_paint.clone();
        let strip = self.embedded_strip.then(|| self.render_strip(cx));
        // VS Code : la liste des terminaux à droite, dès qu'il y en a deux.
        let list = (!self.embedded_strip && self.tabs.len() > 1).then(|| self.render_list(cx));
        let body = self.active_view();
        div()
            .id("terminal-panel")
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(if self.embedded_strip { t.panel } else { t.chrome })
            .when_some(strip, |d, strip| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(px(36.0))
                        .pl(px(6.0))
                        .pr(px(4.0))
                        .border_b_1()
                        .border_color(t.divider)
                        .child(strip),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .flex()
                    .child(div().flex_1().min_w_0().h_full().children(body))
                    .children(list)
                    .child(canvas(|_, _, _| {}, move |_, _, _, _| last_paint.set(Some(Instant::now()))).absolute().size_0()),
            )
    }
}

/// Les actions du terminal, pour l'en-tête du panneau du bas de la coquille.
pub struct TerminalTabs {
    panel: Entity<TerminalPanel>,
    _observe: Subscription,
}

impl TerminalTabs {
    pub fn new(panel: Entity<TerminalPanel>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&panel, |_, _, cx| cx.notify());
        panel.update(cx, |p, cx| p.set_embedded_strip(false, cx));
        Self { panel, _observe: observe }
    }
}

impl Render for TerminalTabs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = self.panel.clone();
        panel.update(cx, |p, cx| p.render_actions(cx))
    }
}
