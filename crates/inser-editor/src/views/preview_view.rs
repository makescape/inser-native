//! Aperçu Markdown d'un onglet (features/preview/PreviewView.tsx, source.ts) : en-tête, puis
//! le rendu (`markdown_nodes`), à jour du document ouvert ou du disque, à un rythme limité.
//! Les liens passent par la liste blanche de `links.rs` ; les ancres font défiler l'aperçu.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::highlighter::SyntaxHighlighter;
use gpui_kit::component::input::Rope;
use gpui_kit::{
    ClipboardItem, Context, FocusHandle, Focusable, InteractiveElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, IntoElement, ParentElement,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, div, point, px,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};
use inser_ui::core::CoreHandle;
use inser_ui::primitives::Lucide;
use inser_ui::workspace::{FileKey, FolderStatus};

use super::common::{header_button, icon, small_icon_button};
use super::markdown_nodes::{Activate, Block, CodeHighlights, RenderCx, TextRegistry, anchor_block, parse_preview, render_blocks};
use crate::links::{LinkTarget, classify_link};
use crate::model::{Folder, GroupId, TabKey, TabKind, remote_label};
use crate::paths::{relative_path, same_file};
use crate::store::{EditorHandle, EditorStore, StoreEvent, normalize, on_core};

/// Mise à jour après la dernière frappe…
pub const QUIET_MS: u64 = 150;
/// … mais au plus tard après ce délai pendant une saisie continue.
pub const MAX_WAIT_MS: u64 = 300;
/// Au-delà de cette taille (caractères, ~1 Mo), une pause est attendue.
pub const LARGE_TEXT: usize = 1_000_000;
/// Pause attendue pour un gros document, sans délai maximal.
pub const LARGE_QUIET_MS: u64 = 800;

/// Attente avant de relire le texte : `elapsed` ms depuis le premier changement de la
/// rafale, `size` la taille du document.
pub fn refresh_wait(elapsed: u64, size: usize) -> u64 {
    if size > LARGE_TEXT { LARGE_QUIET_MS } else { QUIET_MS.min(MAX_WAIT_MS.saturating_sub(elapsed)) }
}

/// Message d'un aperçu sans texte.
pub fn unavailable(folder: Option<&Folder>, message: &str) -> String {
    match folder {
        Some(f) if f.status == FolderStatus::Offline => {
            let who = match &f.remote {
                Some(r) => tr_format!("Host {}", "La machine {}", remote_label(r)),
                None => tr_format!("Folder “{}”", "Le dossier « {} »", f.label),
            };
            tr_format!("{who} is offline. The preview will return after reconnecting.", "{who} est hors ligne : l'aperçu reviendra à la reconnexion.")
        }
        Some(f) if f.status == FolderStatus::Missing => tr_format!("Folder “{}” not found.", "Le dossier « {} » est introuvable.", f.label),
        Some(f) if f.status == FolderStatus::Mounting => tr_format!("Mounting “{}”…", "Montage de « {} »…", f.label),
        _ => tr_format!("Unable to read file: {message}", "Fichier illisible : {message}"),
    }
}

/// Coloration des blocs de code, par (thème, langage, texte).
type CodeCache = Rc<RefCell<HashMap<(usize, String, String), CodeHighlights>>>;

pub struct PreviewView {
    group: GroupId,
    key: TabKey,
    file: FileKey,
    text: Option<Result<SharedString, String>>,
    /// Arbre du texte montré, recalculé à chaque changement du texte.
    blocks: Rc<Vec<Block>>,
    /// Coloration des blocs de code, par (thème, langage, texte).
    code: CodeCache,
    /// Défilement de l'aperçu : gardé tant que l'onglet reste ouvert dans son groupe.
    scroll: ScrollHandle,
    /// Textes et liens du dernier rendu (sélection, Tab entre les liens).
    reg: Rc<RefCell<TextRegistry>>,
    /// Sélection : ancre et tête, en (texte, octet).
    anchor: Option<(usize, usize)>,
    head: Option<(usize, usize)>,
    dragging: bool,
    /// Lien qui a le focus clavier (Tab), activé par Entrée.
    focused_link: Option<usize>,
    mounted: bool,
    focus: FocusHandle,
    /// Début de la rafale de changements en cours.
    first: Option<Instant>,
    /// Incrémenté à chaque relecture : une lecture du disque dépassée ne conclut pas.
    token: u64,
    _timer: Task<()>,
    _read: Task<()>,
    _sub: Subscription,
}

impl PreviewView {
    pub fn new(group: GroupId, key: TabKey, cx: &mut Context<Self>) -> Self {
        let file = key.file().clone();
        let store = EditorHandle::get(cx);
        let sub = cx.subscribe(&store, |this: &mut PreviewView, store, ev: &StoreEvent, cx| match ev {
            StoreEvent::DocChanged(f) if same_file(f, &this.file) => this.schedule(cx),
            // Document ouvert : son onglet recharge le disque, le document prévient.
            StoreEvent::DiskChecked(files)
                if !store.read(cx).buffers.contains_key(&this.file)
                    && files.as_ref().is_none_or(|fs| fs.iter().any(|f| same_file(f, &this.file))) =>
            {
                this.schedule(cx)
            }
            _ => {}
        });
        let mut this = Self {
            group,
            key,
            file,
            text: None,
            blocks: Rc::new(Vec::new()),
            code: Rc::new(RefCell::new(HashMap::new())),
            scroll: ScrollHandle::new(),
            reg: Rc::new(RefCell::new(TextRegistry::default())),
            anchor: None,
            head: None,
            dragging: false,
            focused_link: None,
            mounted: false,
            focus: cx.focus_handle(),
            first: None,
            token: 0,
            _timer: Task::ready(()),
            _read: Task::ready(()),
            _sub: sub,
        };
        this.refresh(cx);
        this
    }

    /// Un changement : relecture après un temps de calme, bornée.
    fn schedule(&mut self, cx: &mut Context<Self>) {
        self.token += 1;
        let now = Instant::now();
        let first = *self.first.get_or_insert(now);
        let size = self.text.as_ref().and_then(|t| t.as_ref().ok()).map(|t| t.len()).unwrap_or(0);
        let wait = refresh_wait(now.duration_since(first).as_millis() as u64, size);
        self._timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(wait)).await;
            this.update(cx, |this, cx| {
                this.first = None;
                this.refresh(cx);
            })
            .ok();
        });
    }

    /// Relit : le document ouvert s'il y en a un, sinon le disque.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.token += 1;
        let token = self.token;
        let store = EditorHandle::get(cx);
        if let Some(text) = store.read(cx).buffer_text(&self.file, cx) {
            self.set_text(Ok(text.into()), cx);
            return;
        }
        let core = CoreHandle::get(cx);
        let (m, p) = (self.file.machine.clone(), self.file.path.clone());
        self._read = cx.spawn(async move |this, cx| {
            let r = on_core(&core, move |c| async move {
                inser_core::commands::fs_read_file(&c.app, m, PathBuf::from(p)).await.map_err(|e| e.to_string())
            })
            .await
            .unwrap_or_else(|| Err(tr("task interrupted", "tâche interrompue").into()));
            this.update(cx, |this, cx| {
                // Le document ouvert entre-temps l'emporte sur ce qui vient du disque.
                if this.token != token || EditorHandle::get(cx).read(cx).buffers.contains_key(&this.file) {
                    return;
                }
                this.set_text(r.map(|t| normalize(&t).into()), cx);
            })
            .ok();
        });
    }

    fn set_text(&mut self, text: Result<SharedString, String>, cx: &mut Context<Self>) {
        if self.text.as_ref() != Some(&text) {
            self.blocks = Rc::new(match &text {
                Ok(t) => parse_preview(t),
                Err(_) => Vec::new(),
            });
            self.code.borrow_mut().clear();
            // Les positions changent avec le texte : sélection et lien focalisé oubliés.
            self.anchor = None;
            self.head = None;
            self.focused_link = None;
            self.text = Some(text);
            cx.notify();
        }
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let store = EditorHandle::get(cx);
        let root = store.read(cx).folder_of(&self.file).map(|f| f.path.clone());
        let rel = relative_path(root.as_deref(), &self.file.path);
        let (group, key, file) = (self.group, self.key.clone(), self.file.clone());
        let name = crate::paths::base_name(&self.file.path).to_string();
        let open_store = store.clone();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .h(px(inser_ui::metrics::BREADCRUMB))
            .pl(px(12.0))
            .pr(px(4.0))
            .border_b_1()
            .border_color(t.divider)
            .text_size(typography::scaled(typography::size::XS, cx))
            .child(icon(Lucide::Eye, 13.0, t.fg_muted))
            .child({
                let path = SharedString::from(self.file.path.clone());
                div()
                    .id("preview-path")
                    .min_w_0()
                    .truncate()
                    .text_color(t.fg)
                    .child(rel)
                    .tooltip(move |window, cx| inser_ui::primitives::tooltip(path.clone(), window, cx))
            })
            .child(div().flex_none().text_color(t.fg_faint).child(tr("Preview", "Aperçu")))
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.0))
                    .child(header_button(
                        "preview-open-file",
                        Lucide::FileText,
                        tr("Open file", "Ouvrir le fichier"),
                        move |_, _, cx| {
                            let file = file.clone();
                            open_store.update(cx, |s, cx| go_to_source(s, file, group, cx));
                        },
                        cx,
                    ))
                    .child(small_icon_button(
                        "preview-close",
                        Lucide::X,
                        13.0,
                        24.0,
                        Some(SharedString::from(inser_ui::keys::in_text(&tr_format!("Close preview of {name} (Ctrl+W)", "Fermer l'aperçu de {name} (Ctrl+W)")))),
                        move |_, _, cx| {
                            let key = key.clone();
                            store.update(cx, |s: &mut EditorStore, cx| s.close_tab(group, key, cx).detach());
                        },
                        cx,
                    )),
            )
    }
}

/// Va au fichier montré : son onglet s'il est ouvert dans un groupe (celui de l'aperçu
/// d'abord), sinon il s'ouvre dans le groupe actif.
pub fn go_to_source(s: &mut EditorStore, file: FileKey, group: GroupId, cx: &mut Context<EditorStore>) {
    let mut order = vec![group];
    order.extend(s.g.groups.keys().copied().filter(|id| *id != group));
    for id in order {
        let twin = crate::model::find_tab(s.g.group_tabs(id), &file, TabKind::File).map(|t| t.key.clone());
        if let Some(key) = twin {
            s.activate(id, &key, cx);
            return;
        }
    }
    s.open_file(file, None, cx).detach();
}

impl Focusable for PreviewView {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PreviewView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let store = EditorHandle::get(cx);
        let folder = store.read(cx).folder_of(&self.file).cloned();
        // Relancé quand le dossier se monte ou se démonte (reconnexion : relu).
        let mounted = folder.as_ref().is_some_and(|f| f.status == FolderStatus::Mounted);
        if mounted != self.mounted {
            self.mounted = mounted;
            if mounted {
                self.refresh(cx);
            }
        }
        let message = |text: String| {
            div()
                .id("preview-message")
                .role(gpui_kit::Role::Label)
                .aria_label(text.clone())
                .flex()
                .justify_center()
                .px(px(24.0))
                .py(px(40.0))
                .text_color(t.fg_muted)
                .child(div().max_w(px(448.0)).text_center().child(text))
        };
        let body = match &self.text {
            None => div().into_any_element(),
            Some(Err(e)) => message(unavailable(folder.as_ref(), e)).into_any_element(),
            Some(Ok(text)) if text.trim().is_empty() => message(tr("Nothing to display", "Rien à afficher").into()).into_any_element(),
            Some(Ok(_)) => {
                let file = self.file.clone();
                let folders: Vec<Folder> = store.read(cx).folders.clone();
                let blocks = self.blocks.clone();
                let scroll = self.scroll.clone();
                let activate_blocks = blocks.clone();
                let has_selection = self.selection().is_some();
                let activate: Activate = Rc::new(move |target, _, cx| {
                    // Fin d'une sélection de texte : pas un clic sur le lien.
                    if !has_selection {
                        follow(target, &activate_blocks, &scroll, cx);
                    }
                });
                let resolve = move |href: &str| classify_link(href, &file, &folders);
                let code = self.code.clone();
                let theme = cx.theme().highlight_theme.clone();
                let theme_key = std::sync::Arc::as_ptr(&theme) as *const () as usize;
                let highlight = move |lang: &str, text: &str| -> CodeHighlights {
                    let Some(grammar) = crate::languages::code_grammar(lang) else { return Vec::new() };
                    if text.len() > super::markdown_nodes::MAX_HIGHLIGHT {
                        return Vec::new();
                    }
                    let key = (theme_key, grammar.to_string(), text.to_string());
                    if let Some(h) = code.borrow().get(&key) {
                        return h.clone();
                    }
                    let mut hl = SyntaxHighlighter::new(grammar);
                    hl.update(None, &Rope::from_str(text), None);
                    let styles = hl.styles(&(0..text.len()), theme.as_ref());
                    code.borrow_mut().insert(key, styles.clone());
                    styles
                };
                let id = SharedString::from(format!("preview-{}-{}", self.group, self.key.id_string()));
                self.reg.borrow_mut().segs.clear();
                self.reg.borrow_mut().links.clear();
                let mut focus_color: gpui_kit::Hsla = t.accent.into();
                focus_color.a = 0.25;
                let rcx = RenderCx {
                    resolve: &resolve,
                    activate,
                    highlight: &highlight,
                    id: id.clone(),
                    reg: self.reg.clone(),
                    selected: self.selection(),
                    focused_link: self.focused_link,
                    selection_color: t.selection.into(),
                    focus_color,
                };
                let children = render_blocks(&blocks, "b", &rcx, cx);
                // Chaque bloc est un enfant direct du défilement : une ancre y mène.
                div()
                    .id(gpui_kit::ElementId::Name(id))
                    .size_full()
                    .overflow_y_scroll()
                    .overflow_x_hidden()
                    .track_scroll(&self.scroll)
                    .py(px(20.0))
                    .text_role(typography::CHAT_MESSAGE, cx)
                    .text_color(t.fg)
                    .children(children.into_iter().map(|c| div().w_full().flex().justify_center().px(px(28.0)).child(div().w_full().max_w(px(824.0)).min_w_0().child(c))))
                    .into_any_element()
            }
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(self.header(cx))
            .child(
                div()
                    .id("preview-body")
                    .track_focus(&self.focus)
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .cursor_text()
                    .on_key_down(cx.listener(Self::on_key))
                    // Sélection du texte à la souris, d'un bloc à l'autre.
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                        window.focus(&this.focus, cx);
                        let hit = this.reg.borrow().hit(ev.position);
                        if ev.modifiers.shift && this.anchor.is_some() {
                            this.head = hit;
                        } else {
                            this.anchor = hit;
                            this.head = hit;
                        }
                        this.dragging = true;
                        this.focused_link = None;
                        cx.notify();
                    }))
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                        if !this.dragging {
                            return;
                        }
                        if ev.pressed_button != Some(MouseButton::Left) {
                            this.dragging = false;
                            return;
                        }
                        let hit = this.reg.borrow().hit(ev.position);
                        if hit.is_some() && hit != this.head {
                            this.head = hit;
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, _| this.dragging = false))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, _| this.dragging = false))
                    .child(body),
            )
    }
}

/// Suit un lien de l'aperçu (clic ou Entrée).
fn follow(target: LinkTarget, blocks: &[Block], scroll: &ScrollHandle, cx: &mut gpui_kit::App) {
    match target {
        LinkTarget::File { file, .. } => {
            // Fichier introuvable : le message d'erreur de l'ouverture.
            EditorHandle::get(cx).update(cx, |s, cx| s.open_file(file, None, cx).detach());
        }
        LinkTarget::External(url) => {
            // Jamais chargée dans la fenêtre : l'adresse est copiée.
            cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
            EditorHandle::get(cx).update(cx, |s, cx| s.flash(tr_format!("Copied link: {url}", "Adresse copiée : {url}"), cx));
        }
        // Les ancres défilent sur place (ce seul aperçu).
        LinkTarget::Anchor(anchor) => {
            if anchor.is_empty() {
                scroll.set_offset(point(px(0.0), px(0.0)));
            } else if let Some(ix) = anchor_block(blocks, &anchor) {
                scroll.scroll_to_top_of_item(ix);
            }
        }
        LinkTarget::Blocked(_) => {}
    }
}

impl PreviewView {
    /// Sélection non vide, ordonnée (début, fin).
    fn selection(&self) -> Option<((usize, usize), (usize, usize))> {
        let (a, h) = (self.anchor?, self.head?);
        (a != h).then(|| if a <= h { (a, h) } else { (h, a) })
    }

    /// Clavier de l'aperçu : copie, tout sélectionner, Tab entre les liens, Entrée pour
    /// suivre le lien, flèches et pages pour défiler.
    fn on_key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let ctrl = k.modifiers.control || k.modifiers.platform;
        match k.key.as_str() {
            "c" if ctrl && !k.modifiers.shift => {
                if let Some(sel) = self.selection() {
                    let text = self.reg.borrow().selected_text(sel);
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
                cx.stop_propagation();
                return;
            }
            "a" if ctrl => {
                self.anchor = Some((0, 0));
                self.head = self.reg.borrow().end();
                cx.notify();
                cx.stop_propagation();
                return;
            }
            "tab" if !ctrl && !k.modifiers.alt => {
                let count = self.reg.borrow().links.len();
                let next = match (self.focused_link, k.modifiers.shift) {
                    (None, false) => (count > 0).then_some(0),
                    (None, true) => count.checked_sub(1),
                    (Some(i), false) => (i + 1 < count).then_some(i + 1),
                    (Some(i), true) => i.checked_sub(1),
                };
                self.focused_link = next;
                cx.notify();
                // Au-delà du premier ou du dernier lien, le focus quitte l'aperçu.
                if let Some(i) = next {
                    if let Some(link) = self.reg.borrow().links.get(i) {
                        self.scroll.scroll_to_item(link.block);
                    }
                    cx.stop_propagation();
                }
                return;
            }
            "enter" if !ctrl => {
                let target = self.focused_link.and_then(|i| self.reg.borrow().links.get(i).map(|l| l.target.clone()));
                if let Some(target) = target {
                    follow(target, &self.blocks.clone(), &self.scroll.clone(), cx);
                    cx.stop_propagation();
                }
                return;
            }
            _ => {}
        }
        // Comme la vue de l'éditeur : l'aperçu actif prend le clavier (flèches, Page
        // suivante… font défiler).
        if k.modifiers.modified() && !(k.modifiers.control && matches!(k.key.as_str(), "home" | "end")) {
            return;
        }
        let scroll = &self.scroll;
        let page = scroll.bounds().size.height - px(40.0);
        let max = scroll.max_offset().y;
        let y = scroll.offset().y;
        let next = match k.key.as_str() {
            "up" => y + px(40.0),
            "down" => y - px(40.0),
            "pageup" => y + page,
            "pagedown" | "space" => y - page,
            "home" => px(0.0),
            "end" => -max,
            _ => return,
        };
        let clamped = next.min(px(0.0)).max(-max);
        scroll.set_offset(point(scroll.offset().x, clamped));
        cx.stop_propagation();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rythme_de_relecture() {
        assert_eq!(refresh_wait(0, 10), QUIET_MS);
        assert_eq!(refresh_wait(200, 10), 100);
        assert_eq!(refresh_wait(400, 10), 0);
        assert_eq!(refresh_wait(5_000, LARGE_TEXT + 1), LARGE_QUIET_MS);
    }

    #[test]
    fn message_d_un_apercu_indisponible() {
        assert_eq!(unavailable(None, "absent"), "Unable to read file: absent");
        let mut f = crate::model::make_folder(&crate::model::FolderSpec::Local { path: "C:\\p".into() }, 1);
        f.status = FolderStatus::Missing;
        assert_eq!(unavailable(Some(&f), "x"), "Folder “p” not found.");
        f.status = FolderStatus::Offline;
        assert_eq!(unavailable(Some(&f), "x"), "Folder “p” is offline. The preview will return after reconnecting.");
    }
}
