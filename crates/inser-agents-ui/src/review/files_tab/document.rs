//! US47 · T248 · Un document interactif rendu en composants GPUI : texte, image, tableau
//! filtrable, série et formulaire borné, sans HTML, script, webview ni réseau.
//!
//! Clavier : ↑ ↓ Début Fin passent d'un bloc à l'autre ; Entrée sur un formulaire prépare sa
//! demande ; Échap refuse la demande en attente ; N annote le bloc courant (Entrée enregistre la
//! note, Échap l'abandonne). Les boutons (filtres, options, note, mode, export, décision) se
//! suivent à la tabulation. Le repli statique (« Vue statique ») montre tout le contenu en texte ;
//! une version incompatible ou illisible ne montre que lui, avec son diagnostic. En statique,
//! ↑ ↓ Page↑ Page↓ Début Fin font défiler ce texte.
//!
//! Annotations : une note privée par bloc, dans l'état du lecteur. Elle n'entre ni dans la
//! révision, ni dans la bibliothèque, ni dans un export ; la vue statique la montre à part.
//!
//! L'état du lecteur (filtres, bloc courant, mode, brouillons, décisions, notes) est privé : il vit dans
//! [`ReaderBook`], par lecteur et par version. Une demande transmise devient un
//! [`DocumentEvent::Handoff`] : un message ordinaire, que la session traite avec ses
//! autorisations habituelles. Rien n'est écrit dans la bibliothèque.
//!
//! « Enregistrer l'export… » est le seul effet de la vue, réservé au lecteur : la vue est figée à
//! l'instant du clic ([`prepare_save`]), le sélecteur standard (`prompt_for_new_path`) propose un
//! nom sûr, et l'écriture n'a lieu qu'après le choix d'un emplacement, si la vue n'a pas changé
//! entre-temps. Si le sélecteur n'est pas disponible, le dossier d'exports privé du profil est
//! annoncé (chemin complet) et attend « Enregistrer ici » ; Échap ou « Annuler » n'écrivent rien.
//! Le document n'impose jamais de chemin.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Image, ImageFormat, ImageSource, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div, img, px, relative,
};
use inser_agents::review::files::document::{
    Destination, ImageBytes, Opening, ReaderBook, confirm_save, prepare_save, private_destination, view_export, write_export,
};
use inser_agents::review::tabs::document::{
    self as model, Block, Body, Decision, FieldKind, Handoff, Mode, Outcome, ReaderState, Revision, SaveRequest, ViewExport, filter_choices,
};
use inser_core::i18n::tr;
use inser_core::store::document_export::safe_file_name;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::{Lucide, focus_ring};
use inser_ui::typography::{self, size};

use super::super::ui::{header_bar, outline_button};

/// Lignes d'un tableau montrées au plus ; l'export de la vue les contient toutes.
pub const SHOWN_ROWS: usize = 200;
/// Une colonne se filtre par valeur si elle en a au plus autant.
pub const CHIP_COLUMNS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocumentEvent {
    /// Une demande transmise par le lecteur : à proposer comme message ordinaire à la session.
    Handoff(Handoff),
}

pub struct DocumentView {
    reader: String,
    opening: Arc<Opening>,
    state: ReaderState,
    book: Entity<ReaderBook>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    images: HashMap<String, Arc<Image>>,
    inputs: HashMap<(String, String), Entity<InputState>>,
    export: Option<ViewExport>,
    handoff: Option<Handoff>,
    notice: Option<String>,
    /// `<données>/exports` résolu par Inser : le dossier privé de repli de ce lecteur y est dérivé.
    exports_root: Option<PathBuf>,
    save_serial: u64,
    /// La demande d'enregistrement en attente du sélecteur standard.
    saving: Option<(u64, SaveRequest)>,
    /// Le dossier privé annoncé, en attente de confirmation.
    offer: Option<(SaveRequest, Destination)>,
    writing: bool,
    saved: Option<PathBuf>,
    /// La saisie d'une note privée, partagée par tous les blocs (un seul bloc annoté à la fois).
    note_input: Entity<InputState>,
    /// Le bloc dont la note est en cours de saisie.
    editing_note: Option<String>,
    /// Le défilement du texte statique (vue statique et repli), piloté aussi au clavier.
    static_scroll: ScrollHandle,
}

/// Pas de défilement du texte statique pour ↑ et ↓.
const STATIC_LINE: f32 = 40.0;

impl EventEmitter<DocumentEvent> for DocumentView {}

/// Ce que l'utilisateur a répondu au sélecteur standard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveChoice {
    Chosen(PathBuf),
    Cancelled,
    /// Le sélecteur n'est pas disponible sur cette plateforme : repli sur le dossier privé annoncé.
    Unavailable,
}

/// Le dossier proposé au sélecteur : Téléchargements, sinon le dossier personnel (lecture seule).
fn suggested_folder() -> PathBuf {
    let home = std::env::home_dir().unwrap_or_default();
    let downloads = home.join("Downloads");
    if downloads.is_dir() { downloads } else { home }
}

fn format_of(media: &str) -> Option<ImageFormat> {
    Some(match media {
        "image/png" => ImageFormat::Png,
        "image/jpeg" | "image/jpg" => ImageFormat::Jpeg,
        "image/gif" => ImageFormat::Gif,
        "image/webp" => ImageFormat::Webp,
        _ => return None,
    })
}

fn decode(images: &std::collections::BTreeMap<String, ImageBytes>) -> HashMap<String, Arc<Image>> {
    images
        .iter()
        .filter_map(|(name, i)| Some((name.clone(), Arc::new(Image::from_bytes(format_of(&i.media)?, i.bytes.as_ref().clone())))))
        .collect()
}

fn number(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 { format!("{x:.0}") } else { format!("{x}") }
}

impl DocumentView {
    /// `reader` : le profil qui lit (son état reste séparé de celui des autres).
    pub fn new(reader: impl Into<String>, opening: Arc<Opening>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let reader = reader.into();
        let book = ReaderBook::global(cx);
        let state = book.read(cx).get(&reader, opening.version());
        let images = match opening.as_ref() {
            Opening::Ready { images, .. } => decode(images),
            Opening::Fallback(_) => HashMap::new(),
        };
        let mut inputs = HashMap::new();
        if let Some(rev) = opening.revision() {
            for b in rev.blocks() {
                let Body::Form { fields, .. } = &b.body else { continue };
                for f in fields.iter().filter(|f| matches!(f.kind, FieldKind::Text { .. })) {
                    let value = state.field(&b.id, &f.id).unwrap_or_default().to_owned();
                    let input = cx.new(|cx| {
                        let mut s = InputState::new(window, cx).placeholder(f.label.clone());
                        s.set_value(value, window, cx);
                        s
                    });
                    inputs.insert((b.id.clone(), f.id.clone()), input);
                }
            }
        }
        let note_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Private note on this block", "Note privée sur ce bloc")));
        Self {
            note_input,
            editing_note: None,
            static_scroll: ScrollHandle::new(),
            reader,
            opening,
            state,
            book,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            images,
            inputs,
            export: None,
            handoff: None,
            notice: None,
            exports_root: None,
            save_serial: 0,
            saving: None,
            offer: None,
            writing: false,
            saved: None,
        }
    }

    /// Le dossier racine des exports privés (`<données>/exports`) ; sans lui, aucun repli.
    pub fn set_exports_root(&mut self, root: Option<PathBuf>) {
        self.exports_root = root;
    }

    /// Le dernier export enregistré par cette vue.
    pub fn saved(&self) -> Option<&Path> {
        self.saved.as_deref()
    }

    /// Le chemin annoncé dans le dossier privé, en attente de confirmation.
    pub fn offer(&self) -> Option<&Path> {
        self.offer.as_ref().map(|(_, d)| d.path())
    }

    fn cancelled(&mut self) {
        self.notice = Some(tr("Export cancelled. Nothing was written.", "Export annulé. Rien n’a été écrit.").into());
    }

    /// « Enregistrer l'export… » : fige la vue maintenant et ouvre le sélecteur standard. Rien
    /// n'est écrit avant le choix d'un emplacement.
    pub fn save_export(&mut self, cx: &mut Context<Self>) {
        if self.saving.is_some() || self.offer.is_some() || self.writing {
            return;
        }
        let request = prepare_save(&self.reader, &self.opening, &self.state);
        let name = safe_file_name(&request.export.file_name);
        self.save_serial += 1;
        let serial = self.save_serial;
        self.saving = Some((serial, request));
        self.notice = None;
        let chosen = cx.prompt_for_new_path(&suggested_folder(), Some(&name));
        cx.spawn(async move |this, cx| {
            let choice = match chosen.await {
                Ok(Ok(Some(path))) => SaveChoice::Chosen(path),
                Ok(Err(_)) => SaveChoice::Unavailable,
                Ok(Ok(None)) | Err(_) => SaveChoice::Cancelled,
            };
            let _ = this.update(cx, |this, cx| {
                // Une réponse tardive (demande déjà tranchée) ne fait rien.
                if this.saving.as_ref().is_some_and(|(s, _)| *s == serial) {
                    this.choose_destination(choice, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Applique la réponse du sélecteur à la demande en attente.
    pub fn choose_destination(&mut self, choice: SaveChoice, cx: &mut Context<Self>) {
        let Some((_, request)) = self.saving.take() else { return };
        match choice {
            SaveChoice::Cancelled => self.cancelled(),
            SaveChoice::Chosen(path) => self.write(request, Destination::Chosen(path), cx),
            SaveChoice::Unavailable => match self.exports_root.as_deref().map(|root| private_destination(root, &request)) {
                None => self.notice = Some(tr("No save location is available. Nothing was written.", "Aucun emplacement d’enregistrement n’est disponible. Rien n’a été écrit.").into()),
                Some(Ok(dest)) => self.offer = Some((request, dest)),
                Some(Err(e)) => self.notice = Some(e.to_string()),
            },
        }
        cx.notify();
    }

    /// « Enregistrer ici » : écrit au chemin annoncé dans le dossier privé.
    pub fn confirm_private(&mut self, cx: &mut Context<Self>) {
        let Some((request, dest)) = self.offer.take() else { return };
        self.write(request, dest, cx);
        cx.notify();
    }

    /// Annule l'enregistrement en attente : rien n'est écrit.
    pub fn cancel_save(&mut self, cx: &mut Context<Self>) {
        if self.offer.take().is_some() | self.saving.take().is_some() {
            self.cancelled();
            cx.notify();
        }
    }

    fn write(&mut self, request: SaveRequest, dest: Destination, cx: &mut Context<Self>) {
        if let Err(r) = confirm_save(&request, &self.reader, &self.opening, &self.state) {
            self.notice = Some(r.label());
            return;
        }
        self.writing = true;
        self.notice = Some(tr("Saving the export…", "Enregistrement de l’export…").into());
        let task = cx.background_executor().spawn(async move { write_export(&request, &dest) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.writing = false;
                match result {
                    Ok(path) => {
                        let p = path.display().to_string();
                        this.notice = Some(tr_format!("Export saved: {p}", "Export enregistré : {p}"));
                        this.saved = Some(path);
                    }
                    Err(e) => this.notice = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn reader(&self) -> &str {
        &self.reader
    }
    pub fn opening(&self) -> &Opening {
        &self.opening
    }
    pub fn state(&self) -> &ReaderState {
        &self.state
    }
    pub fn export(&self) -> Option<&ViewExport> {
        self.export.as_ref()
    }
    pub fn handoff(&self) -> Option<&Handoff> {
        self.handoff.as_ref()
    }
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Le mode affiché : une version sans rendu interactif est toujours statique.
    pub fn mode(&self) -> Mode {
        if self.opening.revision().is_some() { self.state.mode } else { Mode::Static }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let (reader, version, state) = (self.reader.clone(), self.opening.version().to_owned(), self.state.clone());
        self.book.update(cx, |b, _| b.put(&reader, &version, state));
        cx.notify();
    }

    pub fn toggle_mode(&mut self, cx: &mut Context<Self>) {
        if self.opening.revision().is_none() {
            return;
        }
        self.state.mode = match self.state.mode {
            Mode::Interactive => Mode::Static,
            Mode::Static => Mode::Interactive,
        };
        self.save(cx);
    }

    /// Prépare l'export de ce que ce lecteur voit (version et filtres nommés).
    pub fn export_view(&mut self, cx: &mut Context<Self>) {
        self.export = Some(view_export(&self.opening, &self.state));
        cx.notify();
    }

    pub fn toggle_filter(&mut self, block: &str, column: usize, value: &str, cx: &mut Context<Self>) {
        let Some(rev) = self.opening.revision() else { return };
        if self.state.toggle_filter(rev, block, column, value) {
            self.export = None;
            self.save(cx);
        }
    }

    pub fn clear_filter(&mut self, block: &str, cx: &mut Context<Self>) {
        self.state.clear_filter(block);
        self.export = None;
        self.save(cx);
    }

    pub fn choose(&mut self, block: &str, field: &str, value: &str, cx: &mut Context<Self>) {
        let Some(rev) = self.opening.revision() else { return };
        self.notice = self.state.set_field(rev, block, field, value).err().map(|r| r.label());
        self.save(cx);
    }

    /// Prépare la demande du formulaire `block` ; elle attend la décision du lecteur.
    pub fn request(&mut self, block: &str, cx: &mut Context<Self>) {
        let opening = self.opening.clone();
        let Some(rev) = opening.revision() else { return };
        for ((b, f), input) in &self.inputs {
            if b == block {
                let value = input.read(cx).value().to_string();
                if let Err(r) = self.state.set_field(rev, b, f, &value) {
                    self.notice = Some(r.label());
                    cx.notify();
                    return;
                }
            }
        }
        self.notice = self.state.request(rev, block).err().map(|r| r.label());
        self.save(cx);
    }

    /// Décide la demande en attente. Refusée : rien ne se fait.
    pub fn decide(&mut self, decision: Decision, cx: &mut Context<Self>) {
        let opening = self.opening.clone();
        let (Some(rev), Some(id)) = (opening.revision(), self.state.pending().map(|p| p.id.clone())) else { return };
        match self.state.decide(rev, &id, decision) {
            Outcome::Refused => self.notice = Some(tr("Request refused. Nothing was done.", "Demande refusée. Rien n’a été fait.").into()),
            Outcome::Forward(h) => {
                self.notice = Some(tr("Message ready for the session. The usual approvals apply.", "Message prêt pour la session. Les autorisations habituelles s’appliquent.").into());
                self.handoff = Some(h.clone());
                cx.emit(DocumentEvent::Handoff(h));
            }
            Outcome::AlreadyDecided(d) => self.notice = Some(model::Refusal::AlreadyDecided(d).label()),
            Outcome::Unknown => {}
        }
        self.save(cx);
    }

    /// Le bloc dont la note est en cours de saisie.
    pub fn editing_note(&self) -> Option<&str> {
        self.editing_note.as_deref()
    }

    /// Ouvre la saisie de la note privée de `block`, préremplie avec la note actuelle.
    pub fn edit_note(&mut self, block: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rev) = self.opening.revision() else { return };
        if rev.block(block).is_none() {
            return;
        }
        let current = self.state.note(block).unwrap_or_default().to_owned();
        self.note_input.update(cx, |i, cx| {
            i.set_value(current, window, cx);
            i.focus(window, cx);
        });
        self.editing_note = Some(block.to_owned());
        self.notice = None;
        cx.notify();
    }

    /// Enregistre la note saisie dans l'état privé du lecteur. Refusée (trop longue), la saisie
    /// reste ouverte ; rien d'autre n'est écrit.
    pub fn save_note(&mut self, cx: &mut Context<Self>) {
        let opening = self.opening.clone();
        let (Some(rev), Some(block)) = (opening.revision(), self.editing_note.clone()) else { return };
        let text = self.note_input.read(cx).value().to_string();
        match self.state.annotate(rev, &block, &text) {
            Ok(()) => {
                self.editing_note = None;
                self.notice = Some(if self.state.note(&block).is_some() {
                    tr("Note saved. Only you can see it; the document is unchanged.", "Note enregistrée. Elle n’est visible que par toi ; le document est inchangé.").into()
                } else {
                    tr("Note removed.", "Note retirée.").into()
                });
                self.save(cx);
            }
            Err(r) => {
                self.notice = Some(r.label());
                cx.notify();
            }
        }
    }

    /// Abandonne la saisie : la note précédente reste telle quelle.
    pub fn cancel_note(&mut self, cx: &mut Context<Self>) {
        if self.editing_note.take().is_some() {
            self.notice = Some(tr("Note discarded.", "Note abandonnée.").into());
            cx.notify();
        }
    }

    /// Le décalage vertical du texte statique (0 en haut, négatif en descendant).
    pub fn static_offset(&self) -> f32 {
        f32::from(self.static_scroll.offset().y)
    }

    /// Fait défiler le texte statique de `delta` pixels (positif vers le haut), borné.
    fn scroll_static(&mut self, delta: f32, cx: &mut Context<Self>) {
        let max = f32::from(self.static_scroll.max_offset().y).max(0.0);
        let mut offset = self.static_scroll.offset();
        offset.y = px((f32::from(offset.y) + delta).clamp(-max, 0.0));
        self.static_scroll.set_offset(offset);
        cx.notify();
    }

    fn step(&mut self, step: isize, cx: &mut Context<Self>) {
        let opening = self.opening.clone();
        let Some(rev) = opening.revision() else { return };
        self.state.step_focus(rev, step);
        self.scroll.scroll_to_item(self.state.focus);
        self.save(cx);
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        if m.control || m.alt || m.platform {
            return;
        }
        // Pendant la saisie d'une note : Entrée l'enregistre, Échap l'abandonne, rien d'autre ne
        // navigue (les touches vont au champ).
        if self.editing_note.is_some() {
            match e.keystroke.key.as_str() {
                "enter" => self.save_note(cx),
                "escape" => self.cancel_note(cx),
                _ => return,
            }
            // Saisie close : le focus revient à la vue pour continuer au clavier.
            if self.editing_note.is_none() {
                window.focus(&self.focus, cx);
            }
            cx.stop_propagation();
            return;
        }
        // Vue statique ou repli : les flèches font défiler le texte relisible.
        if self.mode() == Mode::Static && self.offer.is_none() {
            let page = f32::from(self.static_scroll.bounds().size.height).max(STATIC_LINE);
            let delta = match e.keystroke.key.as_str() {
                "down" => -STATIC_LINE,
                "up" => STATIC_LINE,
                "pagedown" => -page,
                "pageup" => page,
                "end" => f32::NEG_INFINITY,
                "home" => f32::INFINITY,
                _ => 0.0,
            };
            if delta != 0.0 {
                self.scroll_static(delta.clamp(-1e7, 1e7), cx);
                cx.stop_propagation();
                return;
            }
        }
        let blocks = self.opening.revision().map_or(0, |r| r.blocks().len()) as isize;
        match e.keystroke.key.as_str() {
            "down" => self.step(1, cx),
            "up" => self.step(-1, cx),
            "home" => self.step(-blocks, cx),
            "end" => self.step(blocks, cx),
            "escape" if self.offer.is_some() => self.cancel_save(cx),
            "escape" if self.state.pending().is_some() => self.decide(Decision::Refused, cx),
            // N annote le bloc courant, seulement quand la vue elle-même a le focus (jamais une
            // lettre tapée dans un champ de formulaire).
            "n" if self.mode() == Mode::Interactive && !m.shift && self.focus.is_focused(window) => {
                let opening = self.opening.clone();
                let Some(b) = opening.revision().and_then(|r| r.blocks().get(self.state.focus)) else { return };
                self.edit_note(&b.id, window, cx);
            }
            "enter" => {
                let opening = self.opening.clone();
                let Some(b) = opening.revision().and_then(|r| r.blocks().get(self.state.focus)) else { return };
                if !matches!(b.body, Body::Form { .. }) {
                    return;
                }
                self.request(&b.id, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    // ---------- rendu ----------

    fn caption(text: impl Into<SharedString>, cx: &App) -> gpui_kit::Div {
        let t = cx.tokens();
        div().text_size(typography::scaled(size::XS, cx)).text_color(t.fg_muted).child(text.into())
    }

    fn render_table(&self, rev: &Revision, b: &Block, title: &str, columns: &[String], rows: &[Vec<String>], cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let visible = self.state.visible_rows(rev, &b.id);
        let filter = self.state.filter(&b.id).cloned().unwrap_or_default();
        let mut chips: Vec<AnyElement> = vec![];
        for (c, name) in columns.iter().enumerate() {
            let Some(values) = filter_choices(rev, &b.id, c).filter(|v| v.len() > 1 && v.len() <= CHIP_COLUMNS) else { continue };
            for (i, value) in values.into_iter().enumerate() {
                let on = filter.get(&c).is_some_and(|s| s.contains(&value));
                let label = if on { format!("✓ {name} : {value}") } else { format!("{name} : {value}") };
                let (block, v) = (b.id.clone(), value.clone());
                let weak = cx.entity().downgrade();
                chips.push(outline_button(
                    SharedString::from(format!("doc-filter-{}-{c}-{i}", b.id)),
                    label,
                    false,
                    move |_, _, cx| _ = weak.update(cx, |this, cx| this.toggle_filter(&block, c, &v, cx)),
                    cx,
                ));
            }
        }
        if !filter.is_empty() {
            let block = b.id.clone();
            let weak = cx.entity().downgrade();
            chips.push(outline_button(SharedString::from(format!("doc-filter-clear-{}", b.id)), tr("Clear filters", "Effacer les filtres"), false, move |_, _, cx| {
                _ = weak.update(cx, |this, cx| this.clear_filter(&block, cx))
            }, cx));
        }
        let (shown, total) = (visible.len(), rows.len());
        let count = tr_format!("{shown} of {total} rows", "{shown} lignes sur {total}");
        let line = |cells: &[String], head: bool| {
            div()
                .flex()
                .gap(px(8.0))
                .py(px(2.0))
                .border_b_1()
                .border_color(t.divider)
                .text_color(if head { t.fg_muted } else { t.fg_soft })
                .children(cells.iter().map(|c| div().flex_1().min_w_0().truncate().child(c.clone())))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .when(!title.is_empty(), |d| d.child(div().text_color(t.fg).child(title.to_owned())))
            .when(!chips.is_empty(), |d| d.child(div().flex().flex_wrap().gap(px(4.0)).children(chips)))
            .child(div().id(SharedString::from(format!("doc-count-{}", b.id))).role(gpui_kit::Role::Label).aria_label(count.clone()).child(Self::caption(count, cx)).test_support())
            .child(
                div()
                    .text_size(typography::scaled(size::XS, cx))
                    .child(line(columns, true))
                    .children(visible.iter().take(SHOWN_ROWS).map(|&i| line(&rows[i], false))),
            )
            .when(shown > SHOWN_ROWS, |d| {
                let more = shown - SHOWN_ROWS;
                d.child(Self::caption(tr_format!("{more} more rows: export the view to read them all.", "{more} lignes de plus : exporte la vue pour toutes les lire."), cx))
            })
            .into_any_element()
    }

    fn render_series(&self, title: &str, unit: &str, points: &[model::Point], cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let max = points.iter().map(|p| p.value.abs()).fold(0.0f64, f64::max);
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .when(!title.is_empty(), |d| d.child(div().text_color(t.fg).child(if unit.is_empty() { title.to_owned() } else { format!("{title} ({unit})") })))
            .children(points.iter().enumerate().map(|(i, p)| {
                let ratio = if max > 0.0 { (p.value.abs() / max) as f32 } else { 0.0 };
                let value = format!("{}{}", number(p.value), if unit.is_empty() { String::new() } else { format!(" {unit}") });
                div()
                    .id(("doc-point", i))
                    .role(gpui_kit::Role::Label)
                    .aria_label(format!("{} : {value}", p.label))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(typography::scaled(size::XS, cx))
                    .child(div().w(px(84.0)).flex_none().truncate().text_color(t.fg_muted).child(p.label.clone()))
                    .child(div().flex_1().h(px(8.0)).rounded(px(4.0)).bg(t.divider).child(div().h_full().w(relative(ratio)).rounded(px(4.0)).bg(t.accent)))
                    .child(div().w(px(72.0)).flex_none().text_color(t.fg_soft).child(value))
            }))
            .into_any_element()
    }

    fn render_form(&self, rev: &Revision, b: &Block, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let Body::Form { title, fields, request } = &b.body else { return div().into_any_element() };
        let pending = self.state.pending().filter(|p| p.block == b.id && p.version == rev.version()).cloned();
        let mut out = div().flex().flex_col().gap(px(6.0)).when(!title.is_empty(), |d| d.child(div().text_color(t.fg).child(title.clone())));
        out = out.child(Self::caption(request.label(), cx));
        for f in fields {
            match &f.kind {
                FieldKind::Choice { options } => {
                    let current = self.state.field(&b.id, &f.id).map(str::to_owned).unwrap_or_else(|| options[0].clone());
                    let chips = options.iter().enumerate().map(|(i, o)| {
                        let label = if *o == current { format!("✓ {o}") } else { o.clone() };
                        let (block, field, value) = (b.id.clone(), f.id.clone(), o.clone());
                        let weak = cx.entity().downgrade();
                        outline_button(SharedString::from(format!("doc-option-{}-{}-{i}", b.id, f.id)), label, false, move |_, _, cx| {
                            _ = weak.update(cx, |this, cx| this.choose(&block, &field, &value, cx))
                        }, cx)
                    });
                    out = out.child(Self::caption(f.label.clone(), cx)).child(div().flex().flex_wrap().gap(px(4.0)).children(chips.collect::<Vec<_>>()));
                }
                FieldKind::Text { .. } => {
                    if let Some(input) = self.inputs.get(&(b.id.clone(), f.id.clone())) {
                        out = out.child(Self::caption(f.label.clone(), cx)).child(crate::widgets::settings_ui::field(input, window, cx));
                    }
                }
            }
        }
        match pending {
            None => {
                let block = b.id.clone();
                let weak = cx.entity().downgrade();
                out = out.child(div().flex().child(outline_button(SharedString::from(format!("doc-request-{}", b.id)), tr("Prepare request", "Préparer la demande"), false, move |_, _, cx| {
                    _ = weak.update(cx, |this, cx| this.request(&block, cx))
                }, cx)));
            }
            Some(p) => {
                let what = p.kind.label();
                let ask = tr_format!("The document asks: {what}. Decide; nothing happens otherwise.", "Le document demande : {what}. Décide ; sinon rien ne se fait.");
                let (refuse, forward) = (cx.entity().downgrade(), cx.entity().downgrade());
                out = out.child(
                    div()
                        .id("doc-pending")
                        .role(gpui_kit::Role::Group)
                        .aria_label(ask.clone())
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .p(px(8.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(t.hairline)
                        .child(div().text_color(t.fg_soft).child(ask))
                        .children(p.values.iter().map(|(k, v)| Self::caption(format!("{k} : {v}"), cx)))
                        .child(
                            div()
                                .flex()
                                .gap(px(6.0))
                                .child(outline_button("doc-refuse", tr("Refuse", "Refuser"), false, move |_, _, cx| _ = refuse.update(cx, |this, cx| this.decide(Decision::Refused, cx)), cx))
                                .child(outline_button("doc-forward", tr("Send as a message", "Envoyer comme message"), false, move |_, _, cx| _ = forward.update(cx, |this, cx| this.decide(Decision::Forwarded, cx)), cx)),
                        )
                        .test_support(),
                );
            }
        }
        out.into_any_element()
    }

    fn render_block(&self, rev: &Revision, i: usize, b: &Block, focused: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let ring = crate::theme::ThreadTheme::get(cx).ring;
        let kind = b.body.kind().to_owned();
        let label = tr_format!("Block {} of {}: {kind}", "Bloc {} sur {} : {kind}", i + 1, rev.blocks().len());
        let inner: AnyElement = match &b.body {
            Body::Text { text } => div().text_color(t.fg_soft).child(text.clone()).into_any_element(),
            Body::Image { piece, alt } => match self.images.get(piece) {
                Some(image) => div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(img(ImageSource::Image(image.clone())).max_h(px(180.0)).max_w(relative(1.0)))
                    .when(!alt.is_empty(), |d| d.child(Self::caption(alt.clone(), cx)))
                    .into_any_element(),
                None => {
                    let alt = if alt.is_empty() { piece.clone() } else { alt.clone() };
                    Self::caption(tr_format!("[Image unavailable: {alt}]", "[Image indisponible : {alt}]"), cx).into_any_element()
                }
            },
            Body::Table { title, columns, rows } => self.render_table(rev, b, title, columns, rows, cx),
            Body::Series { title, unit, points } => self.render_series(title, unit, points, cx),
            Body::Form { .. } => self.render_form(rev, b, window, cx),
            Body::Isolated { reason, .. } => {
                let why = reason.label();
                let id = &b.id;
                div()
                    .text_size(typography::scaled(size::XS, cx))
                    .text_color(t.fg_faint)
                    .child(tr_format!("Block {id} ({kind}) isolated: {why}", "Bloc {id} ({kind}) isolé : {why}"))
                    .into_any_element()
            }
        };
        div()
            .id(SharedString::from(format!("doc-block-{}", b.id)))
            .role(gpui_kit::Role::Group)
            .aria_label(label)
            .aria_selected(focused)
            .p(px(8.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(if focused { ring } else { gpui_kit::transparent_black().into() })
            .relative()
            .pr(px(32.0))
            .child(inner)
            .children(self.render_note(b, window, cx))
            .child(div().absolute().top(px(4.0)).right(px(4.0)).child(self.note_toggle(b, cx)))
            .test_support()
            .into_any_element()
    }

    /// « Ajouter / Modifier la note » : une icône en coin du bloc, sans changer sa hauteur. Au
    /// clavier, N annote le bloc courant.
    fn note_toggle(&self, b: &Block, cx: &mut Context<Self>) -> AnyElement {
        let label = if self.state.note(&b.id).is_some() { tr("Edit note", "Modifier la note") } else { tr("Add note", "Ajouter une note") };
        let (block, weak, t) = (b.id.clone(), cx.entity().downgrade(), *cx.tokens());
        // Un bouton de 24 px dans l'ordre de tabulation, sur le modèle de `outline_button`.
        Button::new(SharedString::from(format!("doc-note-edit-{}", b.id)))
            .accessibility_label(label)
            .focus_visible(move |d| d.shadow(vec![focus_ring(t.accent)]))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(px(24.0))
            .rounded(px(6.0))
            .text_color(t.fg_muted)
            .cursor_pointer()
            .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
            .on_click(move |_, window, cx| _ = weak.update(cx, |this, cx| this.edit_note(&block, window, cx)))
            .child(Icon::new(Lucide::SquarePen).with_size(px(12.0)))
            .into_any_element()
    }

    /// La note privée du lecteur sous un bloc, ou sa saisie quand ce bloc est annoté ; rien sinon.
    fn render_note(&self, b: &Block, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let note = self.state.note(&b.id).map(str::to_owned);
        let editing = self.editing_note.as_deref() == Some(b.id.as_str());
        if note.is_none() && !editing {
            return None;
        }
        let mut out = div().flex().flex_col().gap(px(4.0)).mt(px(6.0));
        if let Some(n) = note.filter(|_| !editing) {
            let text = tr_format!("Your note: {n}", "Ta note : {n}");
            out = out.child(
                div()
                    .id(SharedString::from(format!("doc-note-{}", b.id)))
                    .role(gpui_kit::Role::Label)
                    .aria_label(text.clone())
                    .pl(px(8.0))
                    .border_l_2()
                    .border_color(t.accent)
                    .text_size(typography::scaled(size::XS, cx))
                    .text_color(t.fg_soft)
                    .child(text)
                    .test_support(),
            );
        }
        if editing {
            let (save, cancel) = (cx.entity().downgrade(), cx.entity().downgrade());
            out = out.child(crate::widgets::settings_ui::field(&self.note_input, window, cx)).child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(outline_button("doc-note-save", tr("Save note", "Enregistrer la note"), false, move |_, _, cx| _ = save.update(cx, |this, cx| this.save_note(cx)), cx))
                    .child(outline_button("doc-note-cancel", tr("Cancel", "Annuler"), false, move |_, _, cx| _ = cancel.update(cx, |this, cx| this.cancel_note(cx)), cx)),
            );
        }
        Some(out.into_any_element())
    }

    /// Les notes du lecteur en vue statique, à part du contenu : privées, jamais exportées.
    fn render_notes(&self, rev: &Revision, cx: &App) -> Option<AnyElement> {
        let lines: Vec<String> = self
            .state
            .notes_in(rev)
            .map(|(id, n)| {
                let name = match rev.block(id).map(|b| &b.body) {
                    Some(Body::Table { title, .. } | Body::Series { title, .. } | Body::Form { title, .. }) if !title.is_empty() => title.clone(),
                    _ => id.to_owned(),
                };
                format!("- {name} : {n}")
            })
            .collect();
        if lines.is_empty() {
            return None;
        }
        let mut text = vec![tr("Your private notes (not exported):", "Tes notes privées (non exportées) :").to_owned()];
        text.extend(lines);
        Some(self.render_text("doc-notes", text.join("\n"), cx))
    }

    fn render_text(&self, id: &'static str, text: String, cx: &App) -> AnyElement {
        let t = cx.tokens();
        div()
            .id(id)
            .role(gpui_kit::Role::Label)
            .aria_label(text.chars().take(400).collect::<String>())
            .p(px(12.0))
            .text_size(typography::scaled(size::XS, cx))
            .text_color(t.fg_soft)
            .children(text.lines().map(|l| div().min_h(px(14.0)).child(l.to_owned())).collect::<Vec<_>>())
            .test_support()
            .into_any_element()
    }
}

impl Render for DocumentView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let opening = self.opening.clone();
        let (title, number) = match opening.as_ref() {
            Opening::Ready { revision, .. } => (revision.title().to_owned(), revision.number()),
            Opening::Fallback(f) => (f.title.clone(), f.number),
        };
        let mode = self.mode();
        let weak = cx.entity().downgrade();
        let header = header_bar(cx)
            .py(px(6.0))
            .child(
                div()
                    .id("doc-title")
                    .role(gpui_kit::Role::Heading)
                    .aria_label(format!("{title} · v{number}"))
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_color(t.fg_soft)
                    .child(format!("{title} · v{number}"))
                    .test_support(),
            )
            .when(opening.revision().is_some(), |d| {
                let weak = weak.clone();
                let label = if mode == Mode::Static { tr("Interactive view", "Vue interactive") } else { tr("Static view", "Vue statique") };
                d.child(outline_button("doc-mode", label, false, move |_, _, cx| _ = weak.update(cx, |this, cx| this.toggle_mode(cx)), cx))
            })
            .child({
                let weak = weak.clone();
                outline_button("doc-export", tr("Export view", "Exporter la vue"), false, move |_, _, cx| _ = weak.update(cx, |this, cx| this.export_view(cx)), cx)
            })
            .child({
                let weak = weak.clone();
                outline_button("doc-save-export", tr("Save export…", "Enregistrer l’export…"), false, move |_, _, cx| _ = weak.update(cx, |this, cx| this.save_export(cx)), cx)
            });
        let offer = self.offer.as_ref().map(|(_, d)| d.path().display().to_string()).map(|path| {
            let ask = tr(
                "The system save dialog isn’t available. Save the export to Inser’s private exports folder?",
                "Le dialogue d’enregistrement du système n’est pas disponible. Enregistrer l’export dans le dossier d’exports privé d’Inser ?",
            );
            let (here, cancel) = (weak.clone(), weak.clone());
            div()
                .id("doc-save-offer")
                .role(gpui_kit::Role::Group)
                .aria_label(format!("{ask}\n{path}"))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .mx(px(12.0))
                .my(px(6.0))
                .p(px(8.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(t.hairline)
                .child(div().text_color(t.fg_soft).child(ask))
                .child(Self::caption(path, cx))
                .child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(outline_button("doc-save-here", tr("Save here", "Enregistrer ici"), false, move |_, _, cx| _ = here.update(cx, |this, cx| this.confirm_private(cx)), cx))
                        .child(outline_button("doc-save-cancel", tr("Cancel", "Annuler"), false, move |_, _, cx| _ = cancel.update(cx, |this, cx| this.cancel_save(cx)), cx)),
                )
                .test_support()
        });
        let diagnostic = match opening.as_ref() {
            Opening::Fallback(f) => Some(f.diagnostic.label()),
            Opening::Ready { .. } => None,
        };
        let body: AnyElement = match (opening.as_ref(), mode) {
            (Opening::Ready { revision, .. }, Mode::Interactive) => {
                let focus = self.state.focus.min(revision.blocks().len().saturating_sub(1));
                let focused_view = self.focus.is_focused(window);
                let blocks: Vec<AnyElement> = revision.blocks().iter().enumerate().map(|(i, b)| self.render_block(revision, i, b, focused_view && i == focus, window, cx)).collect();
                div()
                    .id("doc-blocks")
                    .role(gpui_kit::Role::Group)
                    .aria_label(tr("Document blocks", "Blocs du document"))
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .p(px(6.0))
                    .children(blocks)
                    .test_support()
                    .into_any_element()
            }
            _ => div()
                .id("doc-static-scroll")
                .track_scroll(&self.static_scroll)
                .overflow_y_scroll()
                .flex_1()
                .min_h_0()
                .child(self.render_text("doc-static", opening.static_text(), cx))
                .children(opening.revision().and_then(|rev| self.render_notes(rev, cx)))
                .into_any_element(),
        };
        div()
            .id("doc-view")
            .key_context("DocumentView")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.on_key(e, window, cx)))
            .on_click(cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)))
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(header)
            .when_some(diagnostic, |d, text| {
                d.child(div().id("doc-diagnostic").role(gpui_kit::Role::Label).aria_label(text.clone()).px(px(12.0)).py(px(6.0)).text_size(typography::scaled(size::XS, cx)).text_color(t.diag_error).child(text).test_support())
            })
            .when_some(self.notice.clone(), |d, text| {
                d.child(div().id("doc-notice").role(gpui_kit::Role::Label).aria_label(text.clone()).px(px(12.0)).py(px(4.0)).text_size(typography::scaled(size::XS, cx)).text_color(t.fg_muted).child(text).test_support())
            })
            .children(offer)
            .child(body)
            .when_some(self.handoff.clone(), |d, h| {
                d.child(
                    div()
                        .border_t_1()
                        .border_color(t.divider)
                        .child(Self::caption(tr("Message for the session (send it from the composer):", "Message pour la session (à envoyer depuis le compositeur) :"), cx).px(px(12.0)).pt(px(6.0)))
                        .child(self.render_text("doc-handoff", h.prompt, cx)),
                )
            })
            .when_some(self.export.clone(), |d, e| {
                d.child(
                    div()
                        .border_t_1()
                        .border_color(t.divider)
                        .max_h(relative(0.4))
                        .child(Self::caption(tr_format!("Exported view · {}", "Vue exportée · {}", e.file_name), cx).px(px(12.0)).pt(px(6.0)))
                        .child(div().id("doc-export-scroll").overflow_y_scroll().child(self.render_text("doc-export-text", e.text, cx))),
                )
            })
    }
}

#[cfg(test)]
mod notes_tests;
#[cfg(test)]
mod save_tests;
#[cfg(test)]
mod tests;
