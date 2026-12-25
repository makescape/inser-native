//! Palette de commandes (`>`), ouverture rapide et aller à la ligne (`:`) : un seul champ,
//! le préfixe choisit le mode (features/palette/Palette.tsx). Couche de la fenêtre
//! (plugin du `Root`), au-dessus de tout : flottante, centrée à 48 px du haut.

pub mod chords;
pub mod file_index;
pub mod fuzzy;
pub mod merge;
pub mod order;
pub mod query;

use std::any::TypeId;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use gpui_kit::base::{Root, RootPlugin, TestSupportExt as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Action, AnyElement, App, AppContext, Context, ElementId, Entity, FocusHandle, FontWeight, HighlightStyle,
    InteractiveElement, IntoElement, KeyBinding, MouseButton, ParentElement, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement, Styled, StyledText, Subscription, UniformListScrollHandle, Window, actions, div, px,
    uniform_list,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};
use inser_ui::actions::{CommandPalette, GoToLine, OpenFile, QuickOpen};
use inser_ui::commands::Commands;
use inser_ui::hooks::Hooks;
use inser_ui::primitives::{Lucide, floating};
use inser_ui::vscode;
use inser_ui::workspace::{FileKey, Folder, FolderId, WorkspaceEvent, WorkspaceHandle};

use crate::file_icon::file_icon;
use crate::git::model::mounted_folders;
use crate::paths::{is_inside, join_path, relative_path, root_depth, split_relative};
use file_index::FileIndexHandle;
use fuzzy::Fuzzy;
use merge::{FolderFile, FolderHits, head_files, merge_hits};
use query::{Mode, format_keystrokes, mode_of, parse_file_query, parse_line_query};

actions!(workbench_palette, [SelectNext, SelectPrevious, PageDown, PageUp, Confirm, Dismiss]);

const ROW_HEIGHT: f32 = 30.0;

/// La palette prend l'allure de la fenêtre qui l'ouvre : celle de VS Code dans l'éditeur.
fn in_editor(cx: &App) -> bool {
    inser_ui::appearance::surface(cx) == inser_ui::appearance::Surface::Editor
}

fn row_height(cx: &App) -> f32 {
    if in_editor(cx) { vscode::ROW } else { ROW_HEIGHT }
}
const VISIBLE_ROWS: usize = 12;
const MAX_FILE_RESULTS: usize = 200;
const MAX_RECENTS: usize = 50;

pub(crate) fn init(cx: &mut App) {
    Root::register_plugin::<PaletteLayer>(cx, |_, _| PaletteLayer { palette: None });
    let ctx = Some("InserPalette > Input");
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, ctx),
        KeyBinding::new("up", SelectPrevious, ctx),
        KeyBinding::new("pagedown", PageDown, ctx),
        KeyBinding::new("pageup", PageUp, ctx),
        KeyBinding::new("enter", Confirm, ctx),
        KeyBinding::new("escape", Dismiss, ctx),
        KeyBinding::new("tab", gpui_kit::NoAction, ctx),
        KeyBinding::new("ctrl-g", GoToLine, None),
    ]);
    cx.on_action(|_: &CommandPalette, cx| open_in_active_window(">", cx));
    cx.on_action(|_: &QuickOpen, cx| open_in_active_window("", cx));
    cx.on_action(|_: &GoToLine, cx| open_in_active_window(":", cx));
    Recents::init(cx);
    chords::init(cx);
}

/// Fichiers récemment actifs, du plus récent au plus ancien (« ouverts » en tête de liste).
#[derive(Default)]
pub struct Recents(pub Vec<FileKey>);

impl gpui_kit::Global for Recents {}

impl Recents {
    fn init(cx: &mut App) {
        cx.set_global(Recents::default());
        if !cx.has_global::<WorkspaceHandle>() {
            return;
        }
        let ws = WorkspaceHandle::get(cx);
        cx.subscribe(&ws, |ws, ev: &WorkspaceEvent, cx| {
            if !matches!(ev, WorkspaceEvent::ActiveFileChanged) {
                return;
            }
            let Some(file) = ws.read(cx).active_file.clone() else { return };
            let list = &mut cx.global_mut::<Recents>().0;
            list.retain(|f| f != &file);
            list.insert(0, file);
            list.truncate(MAX_RECENTS);
        })
        .detach();
    }
}

/// Une palette est-elle ouverte (dans une fenêtre) ?
static OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn is_open(_: &App) -> bool {
    OPEN.load(std::sync::atomic::Ordering::Relaxed)
}

/// Ouvre la palette dans la fenêtre active, après l'action en cours (fenêtre libre).
pub fn open_in_active_window(text: &'static str, cx: &mut App) {
    cx.defer(move |cx| {
        // Une fenêtre pilotée s'ouvre sans le focus : à défaut d'active, la seule ouverte.
        let only = || cx.windows().first().copied().filter(|_| cx.windows().len() == 1);
        let Some(window) = cx.active_window().or_else(only) else { return };
        let _ = window.update(cx, |_, window, cx| open(text, window, cx));
    });
}

/// Ouvre la palette avec `text` (« > » commandes, « » fichiers, « : » ligne).
pub fn open(text: &str, window: &mut Window, cx: &mut App) {
    let Some(layer) = window.root::<Root>().flatten().and_then(|r| r.read(cx).plugin::<PaletteLayer>()) else {
        return;
    };
    // Déjà ouverte : le mode change, la saisie repart du préfixe.
    if let Some(p) = layer.read(cx).palette.clone() {
        p.update(cx, |p, cx| p.set_text(text, window, cx));
        return;
    }
    let palette = cx.new(|cx| Palette::new(text, layer.downgrade(), window, cx));
    layer.update(cx, |l, cx| {
        l.palette = Some(palette.clone());
        cx.notify();
    });
    OPEN.store(true, std::sync::atomic::Ordering::Relaxed);
    palette.update(cx, |p, cx| p.input.update(cx, |s, cx| s.focus(window, cx)));
}

/// La couche de la palette, une par fenêtre.
pub struct PaletteLayer {
    palette: Option<Entity<Palette>>,
}

impl RootPlugin for PaletteLayer {
    fn has_open_layers(&self, _: &App) -> bool {
        self.palette.is_some()
    }
}

impl Render for PaletteLayer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // VS Code l'accroche sous la barre de titre.
        let top = if in_editor(cx) { vscode::TITLE_BAR } else { 48.0 };
        let Some(palette) = self.palette.clone() else { return div().into_any_element() };
        let close = palette.clone();
        div()
            .id("palette-backdrop")
            .size_full()
            .occlude()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                close.update(cx, |p, cx| p.close(window, cx));
            })
            .child(div().flex().justify_center().pt(px(top)).px(px(16.0)).child(palette))
            .into_any_element()
    }
}

/// Une commande disponible.
struct CommandEntry {
    id: &'static str,
    title: SharedString,
    keybinding: Option<SharedString>,
    action: Box<dyn Action>,
}

#[derive(Clone)]
enum Item {
    Command { entry: usize, indexes: Vec<u32> },
    File { folder_id: FolderId, rel: String, folder: Option<String>, indexes: Vec<u32>, is_open: bool },
    Line { line: u32, col: Option<u32> },
}

/// SP-A04 · L'identité d'une ligne, que le choix suit quand la liste change.
#[derive(PartialEq)]
enum Key {
    Command(&'static str),
    File(FolderId, String),
    Line(u32, Option<u32>),
}

pub struct Palette {
    input: Entity<InputState>,
    text: String,
    /// SP-A04 · La ligne choisie. Une seule règle pour tous les modes : quand la liste change
    /// (index des fichiers, taille de la fenêtre), le choix suit son élément par identifiant ;
    /// s'il a disparu, plus rien n'est choisi, même s'il revient, et Entrée n'exécute rien
    /// avant un nouveau choix (flèches, page, clic, saisie).
    selected: Option<usize>,
    /// Une saisie choisit sa première ligne ; liste encore vide, dès qu'elle paraît.
    first: bool,
    items: Vec<Item>,
    status: Option<String>,
    commands: Vec<CommandEntry>,
    /// Les actions disponibles à l'ouverture sans gestionnaire sur le chemin de `previous`
    /// (gestionnaires globaux) : elles le restent tant que la palette est ouverte.
    globals: HashSet<TypeId>,
    /// Focus d'avant l'ouverture : il revient là, et les commandes y sont déclenchées.
    previous: Option<FocusHandle>,
    scroll: UniformListScrollHandle,
    layer: gpui_kit::WeakEntity<PaletteLayer>,
    _subscriptions: Vec<Subscription>,
}

impl Palette {
    fn new(text: &str, layer: gpui_kit::WeakEntity<PaletteLayer>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let previous = window.focused(cx);
        let globals = global_actions(previous.as_ref(), window, cx);
        let commands = available_commands(&globals, previous.as_ref(), window, cx);
        let input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder(tr("Find a file (> commands, : line)", "Rechercher un fichier (> commandes, : ligne)"));
            s.set_value(text.to_string(), window, cx);
            s
        });
        let index = FileIndexHandle::get(cx);
        let subscriptions = vec![
            cx.subscribe(&input, |this, input, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    let text = input.read(cx).value().to_string();
                    this.text_changed(text, cx);
                }
            }),
            cx.observe(&index, |this, _, cx| this.recompute(cx)),
        ];
        let mut this = Self {
            input,
            text: text.to_string(),
            selected: None,
            first: true,
            items: Vec::new(),
            status: None,
            commands,
            globals,
            previous,
            scroll: UniformListScrollHandle::new(),
            layer,
            _subscriptions: subscriptions,
        };
        this.text_changed(text.to_string(), cx);
        this
    }

    fn set_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| {
            s.set_value(text.to_string(), window, cx);
            s.focus(window, cx);
        });
        self.text_changed(text.to_string(), cx);
    }

    fn text_changed(&mut self, text: String, cx: &mut Context<Self>) {
        let was_files = mode_of(&self.text) == Mode::Files;
        self.text = text;
        // Les listes sont gardées tant que la surveillance de leur racine les tient à jour ;
        // sinon elles sont rechargées à chaque ouverture en mode fichiers.
        if mode_of(&self.text) == Mode::Files && (!was_files || self.items.is_empty()) {
            let index = FileIndexHandle::get(cx);
            index.update(cx, |i, cx| i.ensure_all(cx));
        }
        self.first = true;
        self.refresh(None, cx);
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    /// La liste change sous l'utilisateur (l'index notifie) : le choix suit son élément.
    fn recompute(&mut self, cx: &mut Context<Self>) {
        let chosen = self.chosen();
        self.refresh(chosen, cx);
    }

    /// Les commandes disponibles ont changé (taille de la fenêtre, colonne de la fiche) : même
    /// règle, l'identité du choix est lue avant le remplacement.
    fn replace_commands(&mut self, commands: Vec<CommandEntry>, cx: &mut Context<Self>) {
        let chosen = self.chosen();
        self.commands = commands;
        self.refresh(chosen, cx);
    }

    fn key(&self, item: &Item) -> Key {
        match item {
            Item::Command { entry, .. } => Key::Command(self.commands[*entry].id),
            Item::File { folder_id, rel, .. } => Key::File(*folder_id, rel.clone()),
            Item::Line { line, col } => Key::Line(*line, *col),
        }
    }

    fn chosen(&self) -> Option<Key> {
        self.selected.and_then(|ix| self.items.get(ix)).map(|item| self.key(item))
    }

    /// Relit la liste ; `chosen` : l'élément choisi avant, retrouvé à sa nouvelle place ou perdu.
    fn refresh(&mut self, chosen: Option<Key>, cx: &mut Context<Self>) {
        let (items, status) = self.compute(cx);
        self.items = items;
        self.status = status;
        self.selected = match chosen {
            Some(key) => self.items.iter().position(|item| self.key(item) == key),
            None => (self.first && !self.items.is_empty()).then_some(0),
        };
        if let Some(ix) = self.selected {
            self.first = false;
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn compute(&self, cx: &mut Context<Self>) -> (Vec<Item>, Option<String>) {
        let query = self.text.as_str();
        match mode_of(query) {
            Mode::Commands => {
                let q = query[1..].trim();
                if q.is_empty() {
                    let items = (0..self.commands.len()).map(|entry| Item::Command { entry, indexes: vec![] }).collect();
                    return (items, None);
                }
                let mut fuzzy = Fuzzy::new(q, false);
                let mut hits: Vec<(u32, usize, Vec<u32>)> = self
                    .commands
                    .iter()
                    .enumerate()
                    .filter_map(|(i, c)| fuzzy.score(&c.title).map(|(s, idx)| (s, i, idx)))
                    .collect();
                hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                let status = hits.is_empty().then(|| tr("No matching commands.", "Aucune commande correspondante.").to_string());
                (hits.into_iter().map(|(_, entry, indexes)| Item::Command { entry, indexes }).collect(), status)
            }
            Mode::Line => {
                let ws = WorkspaceHandle::get(cx).read(cx);
                if ws.active_file.is_none() {
                    return (vec![], Some(tr("No open files.", "Aucun fichier ouvert.").into()));
                }
                let lines = ws.line_count;
                match parse_line_query(query) {
                    Some((line, col)) => {
                        let line = lines.map_or(line, |n| line.min(n.max(1)));
                        (vec![Item::Line { line, col }], None)
                    }
                    None => (
                        vec![],
                        Some(match lines {
                            Some(n) => tr_format!("Enter a line number from 1 to {n}.", "Saisissez un numéro de ligne entre 1 et {n}."),
                            None => tr("Enter a line number.", "Saisissez un numéro de ligne.").into(),
                        }),
                    ),
                }
            }
            Mode::Files => self.compute_files(cx),
        }
    }

    fn compute_files(&self, cx: &mut Context<Self>) -> (Vec<Item>, Option<String>) {
        let mounted = mounted_folders(cx);
        if mounted.is_empty() {
            return (vec![], Some(tr("Open a folder to find its files.", "Ouvrez un dossier pour retrouver ses fichiers.").into()));
        }
        let index = FileIndexHandle::get(cx);
        let index = index.read(cx);
        let lists: Vec<_> =
            mounted.iter().filter_map(|f| index.slots.get(&f.id).and_then(|s| s.index.clone())).collect();
        if lists.is_empty() {
            let errors: Vec<&String> = mounted.iter().filter_map(|f| index.slots.get(&f.id)?.error.as_ref()).collect();
            let status = if errors.len() == mounted.len() {
                tr_format!("File list unavailable: {}", "Liste des fichiers indisponible : {}", errors[0])
            } else {
                tr("Loading files…", "Chargement des fichiers…").into()
            };
            return (vec![], Some(status));
        }
        let names: HashMap<FolderId, String> = mounted.iter().map(|f| (f.id, f.name.clone())).collect();
        // Le dossier n'est montré que s'il y en a plusieurs.
        let label = |id: FolderId| if mounted.len() > 1 { names.get(&id).cloned() } else { None };
        // Les onglets ouverts (tenus par l'éditeur) ; à défaut, les fichiers récemment actifs.
        let tabs = WorkspaceHandle::get(cx).read(cx).open_files.clone();
        let open = if tabs.is_empty() {
            open_files(&cx.global::<Recents>().0, &mounted)
        } else {
            open_files(&tabs, &mounted)
        };
        let open_keys: HashSet<FolderFile> = open.iter().cloned().collect();
        let item = |file: FolderFile, indexes: Vec<u32>| Item::File {
            folder: label(file.folder_id),
            is_open: open_keys.contains(&file),
            folder_id: file.folder_id,
            rel: file.rel,
            indexes,
        };
        let search = parse_file_query(&self.text).search;
        if search.is_empty() {
            // Sans saisie : les fichiers ouverts d'abord, puis le début des listes.
            let refs: Vec<(FolderId, &[String])> = lists.iter().map(|l| (l.folder_id, l.files.as_slice())).collect();
            let head = head_files(&open, &refs, MAX_FILE_RESULTS);
            let status = head.is_empty().then(|| tr("This folder is empty.", "Ce dossier ne contient aucun fichier.").to_string());
            return (head.into_iter().map(|f| item(f, vec![])).collect(), status);
        }
        let mut fuzzy = Fuzzy::new(&search, true);
        let groups: Vec<FolderHits> = lists
            .iter()
            .map(|l| FolderHits { folder_id: l.folder_id, hits: fuzzy.top(l.files.iter(), MAX_FILE_RESULTS) })
            .collect();
        let hits = merge_hits(groups, MAX_FILE_RESULTS);
        let status = hits.is_empty().then(|| tr("No matching files.", "Aucun fichier correspondant.").to_string());
        (hits.into_iter().map(|h| item(h.file, h.indexes)).collect(), status)
    }

    fn mode(&self) -> Mode {
        mode_of(&self.text)
    }

    fn move_to(&mut self, to: usize, cx: &mut Context<Self>) {
        if self.items.is_empty() {
            return;
        }
        let to = to.min(self.items.len() - 1);
        self.selected = Some(to);
        self.first = false;
        self.scroll.scroll_to_item(to, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Ferme et rend le focus à ce qui l'avait ; s'il n'est plus rendu, à la cible visible que
    /// sa vue désigne (UIX-A01), celle d'où les commandes ont été jugées.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(to) = destination(self.previous.as_ref(), window, cx) {
            window.focus(&to, cx);
        }
        let _ = self.layer.update(cx, |l, cx| {
            l.palette = None;
            cx.notify();
        });
        OPEN.store(false, std::sync::atomic::Ordering::Relaxed);
    }

    fn accept(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.items.get(ix).cloned() else { return };
        self.close(window, cx);
        match item {
            Item::Command { entry, .. } => {
                let action = self.commands[entry].action.boxed_clone();
                window.dispatch_action(action, cx);
            }
            Item::Line { line, col } => {
                let Some(file) = WorkspaceHandle::get(cx).read(cx).active_file.clone() else { return };
                window.dispatch_action(Box::new(OpenFile::at(file, Some(line), col)), cx);
            }
            Item::File { folder_id, rel, .. } => {
                let Some(folder) = mounted_folders(cx).into_iter().find(|f| f.id == folder_id) else { return };
                let q = parse_file_query(&self.text);
                let file = FileKey { machine: folder.root.machine.clone(), path: join_path(&folder.root.path, &rel) };
                let (line, col) = if q.line.is_some() { (q.line, q.col) } else { (None, None) };
                // En mode Agents, les fichiers de l’éditeur restent accessibles quand
                // le harness ne sert pas ceux du fil. Échap, lui, conserve le mode courant.
                if inser_ui::mode::AppMode::is_agents(cx) {
                    window.dispatch_action(Box::new(inser_ui::actions::SwitchToEditor), cx);
                }
                window.dispatch_action(Box::new(OpenFile::at(file, line, col)), cx);
            }
        }
    }

    /// Nom accessible d'une ligne : son texte (titre de la commande, chemin du fichier et son dossier).
    fn item_label(&self, ix: usize) -> SharedString {
        match &self.items[ix] {
            Item::Command { entry, .. } => self.commands[*entry].title.clone(),
            Item::Line { line, col } => match col {
                Some(c) => tr_format!("Go to line {line}, column {c}", "Aller à la ligne {line}, colonne {c}"),
                None => tr_format!("Go to line {line}", "Aller à la ligne {line}"),
            }
            .into(),
            Item::File { rel, folder, .. } => match folder {
                Some(f) => format!("{rel} ({f})").into(),
                None => rel.clone().into(),
            },
        }
    }

    fn render_item(&self, ix: usize, cx: &App) -> AnyElement {
        let t = *cx.tokens();
        let selected = self.selected == Some(ix);
        let item = &self.items[ix];
        let (editor, w) = (in_editor(cx), *cx.workbench());
        let marked_fg = match (editor, selected) {
            (true, true) => w.button_fg,
            (true, false) => w.link,
            _ => t.fg,
        };
        let mark = HighlightStyle { color: Some(marked_fg.into()), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
        let quiet = if editor && selected { w.button_fg } else { t.fg_muted };
        let row = div()
            .id(ElementId::NamedInteger("palette-item".into(), ix as u64))
            .h(px(row_height(cx)))
            .mx(px(4.0))
            .px(px(8.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .rounded(px(if editor { vscode::RADIUS_SMALL } else { 6.0 }))
            .text_role(typography::MENU_ITEM, cx)
            .text_color(t.fg)
            .cursor_pointer()
            // `quickInputList.focusBackground` : le bleu des boutons.
            .when(selected && editor, |d| d.bg(w.button).text_color(w.button_fg))
            .when(selected && !editor, |d| d.bg(t.selection))
            .when(!selected, |d| d.hover(move |s| s.bg(if editor { t.panel_hover } else { t.chrome_hover })));
        let row = match item {
            Item::Command { entry, indexes } => {
                let c = &self.commands[*entry];
                row.child(div().flex_1().min_w_0().truncate().child(marked(&c.title, indexes, 0, mark)))
                    .when_some(c.keybinding.clone(), |d, k| {
                        d.child(
                            div()
                                .flex_none()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(t.hairline)
                                .text_role(typography::KBD, cx)
                                .text_color(quiet)
                                .child(k),
                        )
                    })
            }
            Item::Line { .. } => row.child(div().truncate().child(self.item_label(ix))),
            Item::File { rel, folder, indexes, is_open, .. } => {
                let (dir, name) = split_relative(rel);
                let name_start = (rel.chars().count() - name.chars().count()) as u32;
                row.child(file_icon(name, 14.0, cx))
                    .child(div().flex_none().truncate().child(marked(name, indexes, name_start, mark)))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(typography::scaled(typography::size::XS, cx))
                            .text_color(quiet)
                            .child(marked(dir, indexes, 0, mark)),
                    )
                    .when(folder.is_some() || *is_open, |d| {
                        d.child(
                            div()
                                .ml_auto()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(8.0))
                                .pl(px(8.0))
                                .text_size(typography::scaled(typography::size::XS, cx))
                                .text_color(if editor && selected { w.button_fg } else { t.fg_faint })
                                .when(*is_open, |d| d.child(tr("open", "ouvert")))
                                .when_some(folder.clone(), |d, f| d.child(div().max_w(px(160.0)).truncate().child(f))),
                        )
                    })
            }
        };
        row.into_any_element()
    }
}

/// Texte dont les caractères aux positions `indexes` (décalées de `offset`) sont en semi-gras `fg`.
fn marked(text: &str, indexes: &[u32], offset: u32, style: HighlightStyle) -> StyledText {
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    if !indexes.is_empty() {
        let hit: HashSet<u32> = indexes.iter().filter_map(|i| i.checked_sub(offset)).collect();
        for (ci, (bi, ch)) in text.char_indices().enumerate() {
            if hit.contains(&(ci as u32)) {
                let r = bi..bi + ch.len_utf8();
                match highlights.last_mut() {
                    Some((last, _)) if last.end == r.start => last.end = r.end,
                    _ => highlights.push((r, style)),
                }
            }
        }
    }
    StyledText::new(SharedString::from(text.to_string())).with_highlights(highlights)
}

/// Fichiers (onglets ou récents), rapportés à leur racine montée (la plus profonde qui les contient).
fn open_files(recents: &[FileKey], mounted: &[Folder]) -> Vec<FolderFile> {
    recents
        .iter()
        .filter_map(|key| {
            let folder = mounted
                .iter()
                .filter(|f| f.root.machine == key.machine && is_inside(&f.root.path, &key.path))
                .max_by_key(|f| root_depth(&f.root.path))?;
            Some(FolderFile { folder_id: folder.id, rel: relative_path(&folder.root.path, &key.path) })
        })
        .collect()
}

/// Les commandes du registre dont l'action a un gestionnaire là où était le focus, et dont
/// la condition est vraie ; avec leur raccourci.
/// Dans l'ordre de builtin.ts ; le raccourci affiché est le principal de l'original
/// (« Ctrl+Maj+P », pas F1), sinon celui de GPUI.
/// Les actions disponibles hors du chemin de `previous` : gestionnaires globaux de l'application.
fn global_actions(previous: Option<&FocusHandle>, window: &Window, cx: &App) -> HashSet<TypeId> {
    let available: HashSet<TypeId> = window.available_actions(cx).iter().map(|a| a.as_any().type_id()).collect();
    Commands::all(cx)
        .iter()
        .filter(|c| previous.is_none_or(|p| !window.is_action_available_in(c.action.as_ref(), p)))
        .map(|c| c.action.as_any().type_id())
        .filter(|t| available.contains(t))
        .collect()
}

/// UIX-A01 · Où ira le clavier à la fermeture : le focus d'avant l'ouverture s'il est encore
/// rendu, sinon la cible visible que sa vue désigne ([`Hooks::focus_return`]), sinon lui tel quel.
fn destination(previous: Option<&FocusHandle>, window: &Window, cx: &App) -> Option<FocusHandle> {
    let previous = previous?;
    Some(Hooks::focus_return(previous, window, cx).unwrap_or_else(|| previous.clone()))
}

/// SP-A02 · Les commandes disponibles dans la fenêtre de la palette : celles qu'un gestionnaire
/// de la fenêtre propriétaire, sur le chemin du focus d'avant l'ouverture, prend en charge à la
/// dernière image (ou un gestionnaire global), et dont la condition est vraie. Relue à chaque
/// rendu : une commande qui dépend de la taille de la fenêtre suit son redimensionnement.
/// UIX-A01 : ce focus n'est plus rendu (champ d'une fiche sans colonne) : la disponibilité se
/// juge depuis l'endroit où ira le clavier à la fermeture ([`destination`]).
fn available_commands(globals: &HashSet<TypeId>, previous: Option<&FocusHandle>, window: &Window, cx: &App) -> Vec<CommandEntry> {
    let destination = destination(previous, window, cx);
    let previous = destination.as_ref();
    let mut list: Vec<&inser_ui::commands::Command> = Commands::all(cx)
        .iter()
        .filter(|c| {
            (globals.contains(&c.action.as_any().type_id()) || previous.is_some_and(|p| window.is_action_available_in(c.action.as_ref(), p)))
                && Commands::is_enabled(cx, c.id)
        })
        .collect();
    order::sort_ids(&mut list, |c| c.id);
    list.into_iter()
        .map(|c| CommandEntry {
            id: c.id,
            title: match &c.category {
                Some(cat) => format!("{cat} : {}", c.title).into(),
                None => c.title.clone(),
            },
            keybinding: match order::shown_keybinding(c.id) {
                Some(known) => known.map(|keys| SharedString::from(inser_ui::keys::label(keys))),
                None => window.highest_precedence_binding_for_action(c.action.as_ref()).map(|b| binding_text(&b)),
            },
            action: c.action.boxed_clone(),
        })
        .collect()
}

/// `ctrl-shift-p` d'une liaison GPUI, puis affiché « Ctrl+Maj+P » (« ⇧⌘P » sous macOS).
fn binding_text(binding: &KeyBinding) -> SharedString {
    let steps: Vec<String> = binding
        .keystrokes()
        .iter()
        .map(|k| {
            let step = chords::keystroke_source(k.inner());
            // macOS : la liaison porte Cmd ; le libellé s'écrit comme sous Windows, puis
            // `keys::label` rend les symboles du système.
            if cfg!(target_os = "macos") && !step.contains("ctrl-") { step.replacen("cmd-", "ctrl-", 1) } else { step }
        })
        .collect();
    inser_ui::keys::label(&format_keystrokes(&steps.join(" "))).into()
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // La fenêtre a pu changer (taille, colonne de la fiche) depuis l'ouverture : la liste suit.
        if self.previous.is_some() {
            let commands = available_commands(&self.globals, self.previous.as_ref(), window, cx);
            if commands.iter().map(|c| c.id).ne(self.commands.iter().map(|c| c.id)) {
                self.replace_commands(commands, cx);
            }
        }
        let t = *cx.tokens();
        let mode = self.mode();
        let icon = match mode {
            Mode::Commands => Lucide::ChevronRight,
            Mode::Line => Lucide::Hash,
            Mode::Files => Lucide::Search,
        };
        let index = FileIndexHandle::get(cx);
        let mounted = mounted_folders(cx);
        let (loading, has_index, truncated) = {
            let i = index.read(cx);
            let slots: Vec<_> = mounted.iter().filter_map(|f| i.slots.get(&f.id)).collect();
            let truncated = slots.iter().filter_map(|s| s.index.clone()).find(|l| l.truncated);
            (slots.iter().any(|s| s.loading), slots.iter().any(|s| s.index.is_some()), truncated)
        };
        let truncated_note = (mode == Mode::Files).then_some(truncated).flatten().map(|l| {
            let of = if mounted.len() > 1 {
                mounted.iter().find(|f| f.id == l.folder_id).map(|f| tr_format!(" in “{}”", " de « {} »", f.name)).unwrap_or_default()
            } else {
                String::new()
            };
            tr_format!("Showing the first {} files{of}.", "Liste{of} limitée aux {} premiers fichiers.", crate::search::groups::number(l.files.len()))
        });
        let note = self.status.clone().or(truncated_note);
        let count = self.items.len();
        let editor = in_editor(cx);
        let rows = if editor { 20 } else { VISIBLE_ROWS };
        let list_h = (count.min(rows) as f32) * row_height(cx) + 8.0;
        let entity = cx.entity();
        floating(cx)
            .id("palette")
            .key_context("InserPalette")
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .w_full()
            .max_w(px(600.0))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(if editor { vscode::RADIUS } else { inser_ui::metrics::PANEL_RADIUS }))
            .when(editor, |d| d.border_1().border_color(t.hairline))
            .text_role(typography::BODY, cx)
            .text_color(t.fg)
            // Sans choix, la première flèche ou page choisit le début (bas) ou la fin (haut).
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| {
                let to = this.selected.filter(|s| s + 1 < this.items.len()).map_or(0, |s| s + 1);
                this.move_to(to, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| {
                let last = this.items.len().saturating_sub(1);
                let to = this.selected.filter(|s| *s > 0).map_or(last, |s| s - 1);
                this.move_to(to, cx);
            }))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| {
                let to = this.selected.map_or(0, |s| s + VISIBLE_ROWS - 1);
                this.move_to(to, cx);
            }))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| {
                let last = this.items.len().saturating_sub(1);
                let to = this.selected.map_or(last, |s| s.saturating_sub(VISIBLE_ROWS - 1));
                this.move_to(to, cx);
            }))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                if let Some(ix) = this.selected {
                    this.accept(ix, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| this.close(window, cx)))
            .child(
                div()
                    .map(|d| {
                        if editor {
                            let w = cx.workbench();
                            d.h(px(26.0)).m(px(6.0)).px(px(6.0)).rounded(px(vscode::RADIUS_SMALL)).bg(w.input).border_1().border_color(t.accent)
                        } else {
                            d.h(px(40.0)).px(px(12.0))
                        }
                    })
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.0))
                    .child(Icon::new(icon).with_size(px(15.0)).text_color(t.fg_muted).flex_none())
                    .child(div().flex_1().min_w_0().child(inser_ui::field::bare_input(&self.input, typography::INPUT, cx)))
                    .when(mode == Mode::Files && loading && has_index, |d| {
                        d.child(div().flex_none().text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_faint).child(tr("Refreshing…", "Actualisation…")))
                    }),
            )
            .when(count > 0, |d| {
                d.child(
                    div().when(!editor, |d| d.border_t_1().border_color(t.hairline).pt(px(4.0))).pb(px(4.0)).h(px(list_h)).child(
                        uniform_list("palette-list", count, move |range, _, cx| {
                            let p = entity.read(cx);
                            range
                                .map(|ix| {
                                    let e = entity.clone();
                                    div()
                                        .id(ElementId::NamedInteger("palette-row".into(), ix as u64))
                                        // « Button » et non « ListBoxOption » : ce dernier est un texte statique pour macOS.
                                        .role(gpui_kit::Role::Button)
                                        .aria_label(p.item_label(ix))
                                        .aria_selected(p.selected == Some(ix))
                                        // Interrogeable par les tests d'interface ; sans effet hors tests.
                                        .test_support()
                                        .on_click(move |_, window, cx| e.update(cx, |p, cx| p.accept(ix, window, cx)))
                                        .child(p.render_item(ix, cx))
                                })
                                .collect()
                        })
                        .track_scroll(&self.scroll)
                        .size_full(),
                    ),
                )
            })
            .when_some(note, |d, note| {
                d.child(
                    div()
                        .id("palette-note")
                        .role(gpui_kit::Role::Label)
                        .aria_label(note.clone())
                        .test_support()
                        .border_t_1()
                        .border_color(t.hairline)
                        .px(px(12.0))
                        .py(px(10.0))
                        .text_color(t.fg_muted)
                        .child(note),
                )
            })
    }
}
