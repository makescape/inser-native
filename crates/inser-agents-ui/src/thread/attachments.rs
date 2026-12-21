//! Pièces jointes du compositeur (`thread/Attachments.tsx`, lot 3, AC-3.1) : le menu « + » (le
//! sélecteur de fichiers du système), le collage (fichiers et images du presse-papiers) et le
//! dépôt de fichiers sur le compositeur, dans le brouillon (`compose::drafts`) ; les puces avec
//! leur taille. Limites vérifiées avant toute lecture, erreurs dites (`compose::attachments`).
//! Dans le fil, des puces à la place de la liste de chemins que le harness ajoute au message.
//! Extraits de travail (US07) : la proposition « Ajouter au message » ([`SelectionProposal`]) et
//! les cartes des extraits du brouillon ([`ExcerptCards`]) : aperçu du texte exact, provenance,
//! poids après masquage, retouche, retrait, décalage et actualisation volontaire. Les références
//! consultables (US08) y ont leur carte ([`super::references::reference_card`]). Notes de revue
//! (US10) : une carte par note, avec ses commandes propres et le rattachement explicite.
//! Preuves web (US24) : l'ajout des pièces d'une preuve au brouillon exact
//! ([`attach_proof_files`]), et dans les puces leur genre (fiche, image, enregistrement), un
//! aperçu de l'image ou de la première image d'un enregistrement, et le retrait de chacune.

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ClipboardEntry, ClipboardItem, Context, ElementId, Entity, InteractiveElement, IntoElement, ParentElement,
    PathPromptOptions, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_kit::component::input::{Textarea, TextareaState};
use inser_agents::attention::LOCAL_HOST;
use inser_agents::compose::attachments::web_proof::{MediaSupport, PieceKind, ProofRefusal, check_limits, data_url_bytes, proof_piece};
use inser_agents::compose::attachments::{ListedFile, draft_file, format_size, limit_error, read_file, read_files};
use inser_agents::compose::drafts::{DraftFile, DraftsStore};
use inser_agents::thread::images::capture::Destination;
use inser_agents::compose::excerpts::{DraftScope, Drift, Excerpt, ExcerptRefusal, Origin, Piece, Saved};
use inser_agents::compose::notes::{self, Divergence, ReviewNote};
use inser_agents::harness::Changes;
use inser_agents::store::AgentsStore;
use inser_agents::toasts::{ToastOptions, Tone, toast};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::appearance::FONT_MONO;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _, size};

use super::excerpt_inbox::{ExcerptInbox, SourceCheck, current_profile, target_choices};
use super::queue_tray::{th_icon_button, th_text_button};
use crate::theme::{ThreadTheme, ThreadTypography as _, alpha};
use crate::widgets::menu::{MenuAlign, MenuItem, MenuKey, MenuPopup, MenuState, step_index};

pub fn bash_files_notice() -> &'static str {
    tr(
        "Bash only accepts text. Remove attachments to send this message.",
        "Bash accepte uniquement du texte. Retire les pièces jointes pour envoyer ce message.",
    )
}

// --- Preuves web (US24) ---------------------------------------------------------------------------

struct ProofMedia(MediaSupport);
impl gpui_kit::Global for ProofMedia {}

/// Raccord : ce que l'agent connecté admet en plus d'une image et d'un texte. Sans réglage, une
/// prise animée n'est pas admise : l'image vérifiée et la fiche partent à sa place.
///
/// Ne pas l'activer pour un agent réel tant que les images du flux à 200 % ne sont pas sûres : un
/// enregistrement est fait de ces images, et ses masques peuvent tomber à côté des champs (recette
/// RC79B-A01, `docs/preuve-web.md`).
pub fn set_proof_media_support(cx: &mut App, support: MediaSupport) {
    cx.set_global(ProofMedia(support));
}

pub fn proof_media_support(cx: &App) -> MediaSupport {
    cx.try_global::<ProofMedia>().map_or_else(MediaSupport::default, |m| m.0)
}

/// Le brouillon exact du fil `task` : machine, profil du harness, fil et génération.
pub fn draft_destination(task: &str, cx: &mut App) -> Destination {
    let draft_version = DraftsStore::global(cx).read(cx).draft_generation(task);
    Destination { host: LOCAL_HOST.into(), profile: super::excerpt_inbox::current_profile(cx), task: task.to_string(), draft_version }
}

/// Les noms des pièces du brouillon `task` (pour la version suivante d'une preuve).
pub fn draft_file_names(task: &str, cx: &mut App) -> Vec<String> {
    DraftsStore::global(cx).read(cx).drafts.get(task).map(|d| d.files.iter().map(|f| f.name.clone()).collect()).unwrap_or_default()
}

/// Ajoute les pièces d'une preuve au brouillon `task`, s'il est encore la destination confirmée.
/// Bash, limites et versions sont relus à l'instant ; rien n'est ajouté en cas de refus.
pub fn attach_proof_files(task: &str, destination: &Destination, files: Vec<DraftFile>, cx: &mut App) -> Result<(), ProofRefusal> {
    if AgentsStore::try_global(cx).is_some_and(|store| store.read(cx).text_only()) {
        return Err(ProofRefusal::TextOnly);
    }
    if draft_destination(task, cx) != *destination || destination.task != task {
        return Err(ProofRefusal::DestinationChanged);
    }
    let drafts = DraftsStore::global(cx);
    let mut draft = drafts.read(cx).draft(task);
    if files.iter().any(|f| draft.files.iter().any(|g| g.name == f.name)) {
        // Une autre preuve a pris cette version entre-temps.
        return Err(ProofRefusal::DestinationChanged);
    }
    let sizes: Vec<u64> = draft.files.iter().map(|f| f.size).collect();
    check_limits(&sizes, &files)?;
    draft.files.extend(files);
    drafts.update(cx, |d, cx| d.set_draft(task, draft, cx));
    Ok(())
}

fn files_blocked(cx: &mut App) -> bool {
    if AgentsStore::try_global(cx).is_some_and(|store| store.read(cx).text_only()) {
        toast(cx, tr("Bash only accepts text.", "Bash accepte uniquement du texte."), Tone::Warning, ToastOptions::default());
        return true;
    }
    false
}

/// Les fichiers du brouillon `key` : ajouter (menu, collage, dépôt), retirer ; `reading` : une
/// lecture en cours (`useAttachments`).
pub struct Attachments {
    key: String,
    reading: bool,
    drafts: Entity<DraftsStore>,
}

impl Attachments {
    pub fn new(key: impl Into<String>, cx: &mut Context<Self>) -> Self {
        let key = key.into();
        let drafts = DraftsStore::global(cx);
        let reading = drafts.read(cx).reading_attachments(&key);
        cx.observe(&drafts, |this, drafts, cx| {
            this.reading = drafts.read(cx).reading_attachments(&this.key);
            cx.notify();
        }).detach();
        Self { key, reading, drafts }
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    /// Change de brouillon (le compositeur d'un autre fil).
    pub fn set_key(&mut self, key: impl Into<String>, cx: &mut Context<Self>) {
        self.key = key.into();
        self.reading = self.drafts.read(cx).reading_attachments(&self.key);
        cx.notify();
    }

    pub fn files(&self, cx: &App) -> Vec<DraftFile> {
        self.drafts.read(cx).draft(&self.key).files
    }

    /// Évite de copier les pièces jointes pour vérifier une condition d'envoi.
    pub fn has_files(&self, cx: &App) -> bool {
        self.drafts.read(cx).drafts.get(&self.key).is_some_and(|d| !d.files.is_empty())
    }

    pub fn reading(&self) -> bool {
        self.reading
    }

    fn patch(key: &str, cx: &mut App, change: impl FnOnce(&mut Vec<DraftFile>)) {
        let drafts = DraftsStore::global(cx);
        drafts.update(cx, |d, cx| {
            let mut draft = d.draft(key);
            change(&mut draft.files);
            d.set_draft(key, draft, cx);
        });
    }

    /// Retire le fichier de rang `index`.
    pub fn remove(&mut self, index: usize, cx: &mut Context<Self>) {
        Self::patch(&self.key, cx, |files| {
            if index < files.len() {
                files.remove(index);
            }
        });
    }

    /// Lit `paths` et les joint : les limites comptent ce qui est déjà joint, lu à l'instant.
    pub fn add_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() || files_blocked(cx) {
            return;
        }
        // La lecture appartient au brouillon : la fenêtre d'origine peut fermer entre-temps.
        let drafts = self.drafts.clone();
        let batch = drafts.update(cx, |d, cx| d.begin_attachment_read(&self.key, cx));
        self.reading = true;
        cx.notify();
        let attached = self.files(cx);
        cx.spawn(async move |_, cx| {
            let (read, mut errors) = cx
                .background_executor()
                .spawn(async move {
                    read_files(&attached, &paths, |p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0), |p| read_file(p))
                })
                .await;
            drafts.update(cx, |d, cx| {
                let Some(key) = d.finish_attachment_read(batch, cx) else { return };
                if !read.is_empty() {
                    // Un autre dépôt ou collage a pu se terminer depuis le contrôle initial.
                    let mut draft = d.draft(&key);
                    let sizes = |files: &[DraftFile]| files.iter().map(|f| f.size).collect::<Vec<_>>();
                    if let Some(error) = limit_error(&sizes(&draft.files), &sizes(&read)) {
                        errors.push(error);
                    } else {
                        draft.files.extend(read);
                        d.set_draft(&key, draft, cx);
                    }
                }
                for error in errors {
                    toast(cx, error, Tone::Error, ToastOptions::default());
                }
            });
        })
        .detach();
    }

    /// Joint des fichiers déjà lus (image collée).
    pub fn add_files(&mut self, incoming: Vec<DraftFile>, cx: &mut Context<Self>) {
        if incoming.is_empty() || files_blocked(cx) {
            return;
        }
        let attached = self.files(cx);
        let (read, errors) = read_files(&attached, &incoming, |f| f.size, |f| Ok(f.clone()));
        if !read.is_empty() {
            Self::patch(&self.key, cx, |files| files.extend(read));
        }
        for error in errors {
            toast(cx, error, Tone::Error, ToastOptions::default());
        }
    }

    /// Ouvre le sélecteur de fichiers du système, joint ce qui est choisi.
    pub fn pick(this: &Entity<Self>, cx: &mut App) {
        if files_blocked(cx) {
            return;
        }
        let receiver = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        let this = this.clone();
        cx.spawn(async move |cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                this.update(cx, |this, cx| this.add_paths(paths, cx));
            }
        })
        .detach();
    }

    /// Un collage : fichiers copiés (chemins) ou images ; `true` : pris (rien n'est inséré).
    pub fn paste(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        // Tester avant l'encodage des images. Laisser le champ coller le texte normalement.
        if item.entries().iter().any(|e| !matches!(e, ClipboardEntry::String(_))) && files_blocked(cx) {
            return true;
        }
        let (paths, images) = pasted(item);
        if paths.is_empty() && images.is_empty() {
            return false;
        }
        self.add_paths(paths, cx);
        if !images.is_empty() {
            self.add_files(images, cx);
        }
        true
    }
}

/// Ce qu'un collage apporte : des chemins de fichiers et des images lues.
pub fn pasted(item: &ClipboardItem) -> (Vec<PathBuf>, Vec<DraftFile>) {
    let mut paths = vec![];
    let mut images = vec![];
    for entry in item.entries() {
        match entry {
            ClipboardEntry::ExternalPaths(p) => paths.extend(p.paths().iter().cloned()),
            ClipboardEntry::Image(image) => {
                let ext = format!("{:?}", image.format).to_lowercase();
                images.push(draft_file(&format!("image.{ext}"), &image.bytes));
            }
            ClipboardEntry::String(_) => {}
        }
    }
    (paths, images)
}

type OnPick = Rc<dyn Fn(&mut Window, &mut App)>;

/// Le « + » et son menu : « Joindre des fichiers… » ouvre le sélecteur du système ;
/// « Capturer une fenêtre… » (US25), s'il est fourni, ouvre la prise d'une fenêtre.
#[derive(IntoElement)]
pub struct AttachMenu {
    id: ElementId,
    disabled: bool,
    /// Le « + » du « Composer Panel » : un rond plein de 36 px, l'icône de 20 px.
    panel: bool,
    on_pick: OnPick,
    on_capture: Option<OnPick>,
}

impl AttachMenu {
    pub fn new(id: impl Into<ElementId>, on_pick: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { id: id.into(), disabled: false, panel: false, on_pick: Rc::new(on_pick), on_capture: None }
    }

    /// Ajoute « Capturer une fenêtre… » (US25) : à fournir seulement si un sélecteur de fenêtre
    /// est installé et que le fil accepte des pièces jointes.
    pub fn on_capture(mut self, on_capture: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_capture = Some(Rc::new(on_capture));
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn panel(mut self, panel: bool) -> Self {
        self.panel = panel;
        self
    }
}

impl RenderOnce for AttachMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let menu = window.use_keyed_state(ElementId::Name(format!("{:?}-menu", self.id).into()), cx, |_, cx| MenuState::new(cx));
        let (open, focus, active) = (menu.read(cx).open, menu.read(cx).focus.clone(), menu.read(cx).active);
        let tip: SharedString = tr("Add files or paste or drop them here", "Ajouter des fichiers (ou les coller, ou les déposer ici)").into();
        let (toggle, key_menu, close_menu, item_menu, capture_menu) = (menu.clone(), menu.clone(), menu.clone(), menu.clone(), menu.clone());
        let (pick, pick_key) = (self.on_pick.clone(), self.on_pick.clone());
        let (capture, capture_key) = (self.on_capture.clone(), self.on_capture.clone());
        let count = if capture.is_some() { 2 } else { 1 };
        // Le rond plein du panneau s'éclaircit au survol, comme un bouton secondaire.
        let hover = if self.panel { inser_ui::tokens::mix(th.panel_control, 0.85, th.foreground) } else { th.accent };
        div()
            .relative()
            .flex()
            .flex_none()
            .child(
                div()
                    .id(self.id.clone())
                    .role(gpui_kit::Role::Button)
                    .aria_label(tip.clone())
                    .aria_expanded(open)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .map(|d| {
                        if self.panel {
                            d.size(th.rem(2.25)).bg(th.panel_control).text_color(th.foreground)
                        } else {
                            // Studio : même cran qu'Envoyer, sans cercle.
                            d.size(px(if th.studio { 24.0 } else { 28.0 }))
                                .when(!th.studio, |d| d.border_1().border_color(alpha(th.veil, 0.10)))
                                .text_color(th.muted_fg)
                        }
                    })
                    .when(open, |d| d.bg(hover))
                    .when(self.disabled, |d| d.opacity(0.64))
                    .when(!self.disabled, |d| {
                        d.cursor_pointer().hover(move |s| s.bg(hover)).on_click(move |_, w, cx| {
                            toggle.update(cx, |m, cx| m.toggle_popup(Some(0), w, cx))
                        })
                    })
                    .when(!open, |d| d.tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx)))
                    .child(Icon::new(Lucide::Plus).with_size(if self.panel { th.rem(1.25) } else { th.rem(1.0) }))
                    .test_support(),
            )
            .when(open, |d| {
                d.child(
                    MenuPopup::localized("attach-menu", "Add", "Ajouter")
                        .align(MenuAlign::Start)
                        .width(th.rem(15.0))
                        .track_focus(&focus)
                        .on_key(move |key, w, cx| match key {
                            MenuKey::Close => key_menu.update(cx, |m, cx| {
                                m.close(None, w, cx);
                                cx.notify();
                            }),
                            MenuKey::Activate => {
                                let chosen = key_menu.update(cx, |m, cx| {
                                    let chosen = m.active;
                                    m.close(None, w, cx);
                                    cx.notify();
                                    chosen
                                });
                                match (chosen, capture_key.as_ref()) {
                                    (Some(1), Some(capture)) => capture(w, cx),
                                    _ => pick_key(w, cx),
                                }
                            }
                            MenuKey::Step(step) => key_menu.update(cx, |m, cx| {
                                m.active = step_index(&vec![true; count], m.active, step);
                                cx.notify();
                            }),
                        })
                        .on_close(move |w, cx| {
                            close_menu.update(cx, |m, cx| {
                                m.close(None, w, cx);
                                cx.notify();
                            })
                        })
                        .child(
                            MenuItem::new("attach-files")
                                .name(tr("Attach files…", "Joindre des fichiers…"))
                                .active(active.is_none_or(|i| i == 0))
                                .on_select(move |_, w, cx| {
                                    item_menu.update(cx, |m, cx| {
                                        m.close(None, w, cx);
                                        cx.notify();
                                    });
                                    pick(w, cx);
                                })
                                .child(div().flex_none().text_color(th.muted_fg).child(Icon::new(Lucide::Paperclip).with_size(th.rem(1.0))))
                                .child(div().th_role(typography::MENU_ITEM, &th).child(tr("Attach files…", "Joindre des fichiers…"))),
                        )
                        // US25 : le sélecteur du système ne s'ouvre qu'à ce choix explicite.
                        .when_some(capture, |popup, capture| {
                            let name = tr("Capture a window…", "Capturer une fenêtre…");
                            popup.child(
                                MenuItem::new("attach-capture-window")
                                    .name(name)
                                    .active(active == Some(1))
                                    .on_select(move |_, w, cx| {
                                        capture_menu.update(cx, |m, cx| {
                                            m.close(None, w, cx);
                                            cx.notify();
                                        });
                                        capture(w, cx);
                                    })
                                    .child(div().flex_none().text_color(th.muted_fg).child(Icon::new(Lucide::AppWindow).with_size(th.rem(1.0))))
                                    .child(div().th_role(typography::MENU_ITEM, &th).child(name)),
                            )
                        }),
                )
            })
    }
}

type OnRemove = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Les puces des fichiers joints au brouillon, avec leur taille ; la croix les retire.
#[derive(IntoElement)]
pub struct AttachmentChips {
    files: Vec<DraftFile>,
    reading: bool,
    on_remove: OnRemove,
}

impl AttachmentChips {
    pub fn new(files: Vec<DraftFile>, reading: bool, on_remove: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        Self { files, reading, on_remove: Rc::new(on_remove) }
    }
}

/// L'icône d'une pièce : genre d'une pièce de preuve web (US24), sinon fichier.
fn piece_icon(name: &str) -> Lucide {
    match proof_piece(name).map(|p| p.kind) {
        Some(PieceKind::Sheet) => Lucide::Globe,
        Some(PieceKind::Image) => Lucide::Image,
        Some(PieceKind::Clip) => Lucide::Film,
        None => Lucide::FileText,
    }
}

/// L'aperçu d'une image de preuve du brouillon (la première image d'un enregistrement).
fn proof_preview(file: &DraftFile, th: &ThreadTheme, window: &mut Window, cx: &mut App) -> Option<gpui_kit::AnyElement> {
    let kind = proof_piece(&file.name)?.kind;
    if kind == PieceKind::Sheet {
        return None;
    }
    let bytes = data_url_bytes(&file.content)?;
    let (w, h) = inser_core::backend::preview::png_dimensions(&bytes)?;
    let frames = inser_core::backend::preview::proof::apng_frames(&bytes);
    let caption: SharedString = match frames {
        Some(n) => tr_format!("{} · recording, {n} frames, first frame shown", "{} · enregistrement, {n} images, première image montrée", file.name),
        None => tr_format!("{} · {w} × {h} px", "{} · {w} × {h} px", file.name),
    }
    .into();
    let scale = (360.0 / w as f32).min(200.0 / h as f32).min(1.0);
    let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, bytes);
    Some(
        div()
            .id("attached-preview-panel")
            .role(gpui_kit::Role::Image)
            .aria_label(caption.clone())
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .w(px(w as f32 * scale))
                    .h(px(h as f32 * scale))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(th.border)
                    .overflow_hidden()
                    .child(crate::widgets::painted::Still::draft(image, window, cx)),
            )
            .child(div().text_size(th.text(size::XS)).text_color(th.muted_fg).child(caption))
            .test_support()
            .into_any_element(),
    )
}

impl RenderOnce for AttachmentChips {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.files.is_empty() && !self.reading {
            return div().into_any_element();
        }
        let th = ThreadTheme::get(cx);
        // US24 : la pièce de preuve dont l'aperçu est déplié (par nom ; retirée, l'aperçu disparaît).
        let shown = window.use_keyed_state("attached-preview", cx, |_, _| None::<String>);
        let open = shown.read(cx).clone();
        let preview = open.as_ref().and_then(|name| self.files.iter().find(|f| f.name == *name)).and_then(|f| proof_preview(f, &th, window, cx));
        let row = div()
            .flex()
            .flex_wrap()
            .gap(px(6.0))
            .children(self.files.into_iter().enumerate().map(|(i, f)| {
                let remove = self.on_remove.clone();
                let toggle = matches!(proof_piece(&f.name).map(|p| p.kind), Some(PieceKind::Image | PieceKind::Clip)).then(|| {
                    let (state, name) = (shown.clone(), f.name.clone());
                    let expanded = open.as_deref() == Some(f.name.as_str());
                    th_icon_button(("preview-attached", i), if expanded { Lucide::EyeOff } else { Lucide::Eye }, tr_format!("Preview {}", "Aperçu de {}", f.name), &th)
                        .size(th.rem(1.25))
                        .aria_expanded(expanded)
                        .on_click(move |_, _, cx| {
                            state.update(cx, |s, cx| {
                                *s = if s.as_deref() == Some(name.as_str()) { None } else { Some(name.clone()) };
                                cx.notify();
                            })
                        })
                        .test_support()
                });
                let icon = piece_icon(&f.name);
                div()
                    .id(("attached", i))
                    .flex()
                    .h(th.rem(1.5))
                    .max_w(th.rem(14.0))
                    .items_center()
                    .gap(px(4.0))
                    .rounded(px(6.0))
                    .bg(th.accent)
                    .pl(px(6.0))
                    .pr(px(2.0))
                    .text_size(th.text(size::XS))
                    .text_color(th.foreground)
                    .child(div().flex_none().text_color(th.muted_fg).child(Icon::new(icon).with_size(th.rem(0.75))))
                    .child(div().min_w_0().truncate().child(crate::widgets::overflow_text("file-name", f.name.clone())))
                    .child(div().flex_none().tabular_nums().text_color(th.muted_fg).child(format_size(f.size)))
                    .children(toggle)
                    .child(
                        th_icon_button(("remove", i), Lucide::X, tr_format!("Remove {}", "Retirer {}", f.name), &th)
                            .size(th.rem(1.25))
                            .on_click(move |_, w, cx| remove(i, w, cx))
                            .test_support(),
                    )
            }))
            .when(self.reading, |d| {
                d.child(div().flex().h(th.rem(1.5)).items_center().px(px(6.0)).text_size(th.text(size::XS)).text_color(th.muted_fg).child(tr("Reading files…", "Lecture des fichiers…")))
            });
        div().flex().flex_col().gap(px(6.0)).px(px(12.0)).pt(px(12.0)).child(row).children(preview).into_any_element()
    }
}

/// Dans le fil : les fichiers qu'un message de l'utilisateur a joints (leur nom seul, comme le
/// harness l'a écrit ; le chemin en info-bulle).
#[derive(IntoElement)]
pub struct SentFiles {
    files: Vec<ListedFile>,
}

impl SentFiles {
    pub fn new(files: Vec<ListedFile>) -> Self {
        Self { files }
    }
}

impl RenderOnce for SentFiles {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        div().mb(px(6.0)).flex().flex_wrap().justify_end().gap(px(6.0)).children(self.files.into_iter().enumerate().map(|(i, f)| {
            let tip: SharedString = f.path.clone().into();
            div()
                .id(("sent-file", i))
                .flex()
                .h(th.rem(1.5))
                .max_w(th.rem(14.0))
                .items_center()
                .gap(px(4.0))
                .rounded(px(6.0))
                .bg(th.accent)
                .px(px(6.0))
                .text_size(th.text(size::XS))
                .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                .child(div().flex_none().text_color(th.muted_fg).child(Icon::new(Lucide::FileText).with_size(th.rem(0.75))))
                .child(div().min_w_0().truncate().child(f.name))
        }))
    }
}

// --- Extraits de travail (US07) ---------------------------------------------------------------

/// Ce qu'une carte d'extrait demande au compositeur (la retouche se fait dans son champ).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExcerptEvent {
    /// Ouvrir la retouche de `id` avec le texte retenu.
    Edit { id: String, text: String, version: u64 },
    /// Garder la retouche en cours.
    SaveEdit,
    CancelEdit,
}

type OnExcerpt = Rc<dyn Fn(ExcerptEvent, &mut Window, &mut App)>;

/// « 2 valeurs sensibles masquées ».
pub fn masked_label(n: usize) -> String {
    if n == 1 {
        tr("1 sensitive value masked", "1 valeur sensible masquée").to_string()
    } else {
        tr_format!("{n} sensitive values masked", "{n} valeurs sensibles masquées")
    }
}

/// Le poids après masquage et le plafond qui s'applique : « 1,2 Kio sur 32 Kio ».
pub fn excerpt_size_label(bytes: usize, limit: usize) -> String {
    tr_format!("{} of {}", "{} sur {}", format_size(bytes as u64), format_size(limit as u64))
}

/// Le motif d'un refus, dit dans une notification. Un refus d'écriture est déjà dit par le
/// brouillon et signalé sur les cartes.
fn say_refusal(result: Result<Saved, ExcerptRefusal>, cx: &mut App) {
    if let Err(refusal) = result {
        toast(cx, refusal.message(), Tone::Error, ToastOptions::default());
    }
}

fn excerpt_icon(origin: &Origin) -> Lucide {
    match origin {
        Origin::File { .. } => Lucide::FileText,
        Origin::Terminal { .. } => Lucide::SquareTerminal,
    }
}

pub(super) fn notice(id: impl Into<ElementId>, text: impl Into<SharedString>, color: gpui_kit::Rgba, th: &ThreadTheme) -> gpui_kit::Stateful<gpui_kit::Div> {
    let text: SharedString = text.into();
    div()
        .id(id)
        .role(gpui_kit::Role::Label)
        .aria_label(text.clone())
        .text_size(th.text(size::XS))
        .text_color(color)
        .child(text)
}

/// Le texte exact retenu, en police à chasse fixe, défilant au-delà de quelques lignes.
pub(super) fn preview(id: impl Into<ElementId>, text: &str, th: &ThreadTheme) -> gpui_kit::Stateful<gpui_kit::Div> {
    let label: SharedString = tr("Exact text to send", "Texte exact envoyé").into();
    div()
        .id(id)
        .role(gpui_kit::Role::Group)
        .aria_label(label)
        .max_h(th.rem(8.0))
        .overflow_y_scroll()
        .rounded(px(6.0))
        .bg(th.code_background)
        .px(px(8.0))
        .py(px(6.0))
        .font_family(FONT_MONO)
        .text_size(th.text(size::XS))
        .text_color(th.foreground)
        .whitespace_normal()
        .children(text.split('\n').map(|line| div().min_h(th.rem(1.0)).child(line.to_string())))
}

/// Les extraits joints au brouillon `task` : provenance, plage, poids après masquage, aperçu du
/// texte exact, retouche, retrait, décalage avec la source et actualisation volontaire.
#[derive(IntoElement)]
pub struct ExcerptCards {
    task: String,
    editing: Option<(String, Entity<TextareaState>)>,
    on_event: OnExcerpt,
}

impl ExcerptCards {
    pub fn new(
        task: impl Into<String>,
        editing: Option<(String, Entity<TextareaState>)>,
        on_event: impl Fn(ExcerptEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self { task: task.into(), editing, on_event: Rc::new(on_event) }
    }
}

impl RenderOnce for ExcerptCards {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let drafts = DraftsStore::global(cx);
        let (set, hidden, saved) = {
            let d = drafts.read(cx);
            (d.excerpt_set(&self.task).cloned(), d.excerpts_hidden(&self.task), d.excerpts_saved(&self.task))
        };
        let pieces = set.as_ref().map(|s| s.pieces.clone()).unwrap_or_default();
        if pieces.is_empty() && !hidden {
            return div().into_any_element();
        }
        let version = set.as_ref().map_or(0, |s| s.version);
        let count = pieces.len();
        let has_notes = pieces.iter().any(|p| matches!(p, Piece::Note(_)));
        // Le diff de session présent : chaque note y est comparée pour signaler une divergence.
        let session = AgentsStore::try_global(cx).and_then(|s| notes::session_changes(s.read(cx), &self.task).cloned());
        let inbox = ExcerptInbox::global(cx);
        let task = self.task.clone();
        div()
            .id("composer-excerpts")
            .role(gpui_kit::Role::List)
            .aria_label(tr("Excerpts and references in this message", "Extraits et références du message"))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .px(px(12.0))
            .pt(px(12.0))
            .when(hidden, |d| {
                d.child(notice(
                    "excerpts-unreadable",
                    tr(
                        "Saved excerpts can’t be read right now. Sending waits until they can.",
                        "Les extraits gardés ne peuvent pas être relus. L’envoi attend qu’ils le soient.",
                    ),
                    th.warning_fg,
                    &th,
                ))
            })
            .when(!saved, |d| {
                d.child(notice(
                    "excerpts-unsaved",
                    tr(
                        "Excerpts aren’t saved. They’ll be lost if Inser closes before sending.",
                        "Extraits non gardés. Ils seront perdus si Inser se ferme avant l’envoi.",
                    ),
                    th.warning_fg,
                    &th,
                ))
            })
            .when(has_notes, |d| {
                d.child(notice(
                    "notes-private",
                    tr(
                        "Review notes are sent privately to this session’s agent. Nothing is published on GitHub.",
                        "Les notes de revue partent en privé à l’agent de cette session. Rien n’est publié sur GitHub.",
                    ),
                    th.muted_fg,
                    &th,
                ).test_support())
            })
            .children(pieces.into_iter().enumerate().map(|(i, piece)| {
                let (task, inbox, on_event) = (task.clone(), inbox.clone(), self.on_event.clone());
                match piece {
                    Piece::Excerpt(e) => {
                        let check = inbox.read(cx).source_check(&task, &e.id).cloned();
                        let editing = self.editing.as_ref().filter(|(id, _)| *id == e.id).map(|(_, input)| input.clone());
                        excerpt_card(i, &task, version, e, check, editing, inbox, on_event, &th).into_any_element()
                    }
                    Piece::Reference(r) => super::references::reference_card(i, &task, version, r, &th, cx).into_any_element(),
                    Piece::Note(n) => {
                        let editing = self.editing.as_ref().filter(|(id, _)| *id == n.id).map(|(_, input)| input.clone());
                        let place = NotePlace { index: i, count, version };
                        note_card(place, &task, n, session.as_ref(), editing, inbox, on_event, &th)
                    }
                    Piece::Other { kind, id, preview: shown, .. } => {
                        let remove = id.map(|id| {
                            th_icon_button(("excerpt-remove", i), Lucide::X, tr("Remove", "Retirer"), &th).on_click(move |_, _, cx| {
                                let result = inbox.update(cx, |b, cx| b.remove(&task, &id, version, cx));
                                say_refusal(result, cx);
                            })
                        });
                        let label = tr_format!("Piece from a newer version ({kind})", "Pièce d’une version plus récente ({kind})");
                        div()
                            .id(("excerpt-other", i))
                            .role(gpui_kit::Role::ListItem)
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .rounded(px(8.0))
                            .bg(th.accent)
                            .p(px(6.0))
                            .child(div().flex().items_center().gap(px(4.0)).text_size(th.text(size::XS))
                                .child(div().flex_1().min_w_0().truncate().child(label)).children(remove))
                            .child(match shown {
                                Some(text) => preview(("excerpt-other-preview", i), &text, &th).into_any_element(),
                                None => notice(("excerpt-other-blocked", i), ExcerptRefusal::UnknownPiece.message(), th.error_fg, &th).into_any_element(),
                            })
                            .into_any_element()
                    }
                }
            }))
            .into_any_element()
    }
}

#[allow(clippy::too_many_arguments)]
fn excerpt_card(
    i: usize,
    task: &str,
    version: u64,
    e: Excerpt,
    check: Option<SourceCheck>,
    editing: Option<Entity<TextareaState>>,
    inbox: Entity<ExcerptInbox>,
    on_event: OnExcerpt,
    th: &ThreadTheme,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let name = e.origin.label();
    let mut details = vec![e.lines_label()];
    if let Origin::File { unsaved: true, .. } = e.origin {
        details.push(tr("unsaved changes", "modifications non enregistrées").to_string());
    }
    if e.origin.is_remote() {
        details.push(e.origin.machine().to_string());
    }
    if e.edited {
        details.push(tr("edited", "retouché").to_string());
    }
    let size = format_size(e.bytes() as u64);
    let (remove_inbox, remove_task, remove_id) = (inbox.clone(), task.to_string(), e.id.clone());
    let remove = th_icon_button(("excerpt-remove", i), Lucide::X, tr_format!("Remove {name}", "Retirer {name}"), th)
        .size(th.rem(1.25))
        .on_click(move |_, _, cx| {
            let result = remove_inbox.update(cx, |b, cx| b.remove(&remove_task, &remove_id, version, cx));
            say_refusal(result, cx);
        })
        .test_support();
    let (edit_event, edit_id, edit_text) = (on_event.clone(), e.id.clone(), e.text.clone());
    let edit = th_icon_button(("excerpt-edit", i), Lucide::Pencil, tr_format!("Edit {name}", "Retoucher {name}"), th)
        .size(th.rem(1.25))
        .on_click(move |_, w, cx| edit_event(ExcerptEvent::Edit { id: edit_id.clone(), text: edit_text.clone(), version }, w, cx))
        .test_support();
    let source = match check {
        Some(SourceCheck::Drift(Drift::Changed)) => {
            let (inbox, task, id) = (inbox.clone(), task.to_string(), e.id.clone());
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(notice(("excerpt-drift", i), tr(
                        "The file changed since this excerpt was taken. The text above is what will be sent.",
                        "Le fichier a changé depuis cet extrait. C’est le texte ci-dessus qui partira.",
                    ), th.warning_fg, th).flex_1())
                    .child(
                        th_text_button(("excerpt-refresh", i), tr("Update from file", "Reprendre du fichier"), true, th)
                            .on_click(move |_, _, cx| {
                                let result = inbox.update(cx, |b, cx| b.refresh(&task, &id, version, cx));
                                say_refusal(result, cx);
                            })
                            .test_support(),
                    )
                    .into_any_element(),
            )
        }
        Some(SourceCheck::Drift(Drift::Missing)) => Some(
            notice(("excerpt-missing", i), tr("These lines no longer exist in the file.", "Ces lignes n’existent plus dans le fichier."), th.warning_fg, th)
                .into_any_element(),
        ),
        Some(SourceCheck::Unreadable(error)) => Some(
            notice(("excerpt-unreadable", i), tr_format!("The file can’t be read now ({error}).", "Le fichier ne peut pas être relu ({error})."), th.muted_fg, th)
                .into_any_element(),
        ),
        Some(SourceCheck::Drift(Drift::Same)) | None => None,
    };
    let body = match editing {
        Some(input) => {
            let (save, cancel) = (on_event.clone(), on_event);
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div().rounded(px(6.0)).bg(th.code_background).px(px(6.0)).font_family(FONT_MONO).text_size(th.text(size::XS))
                        .child(Textarea::new(&input).appearance(false).aria_label(tr_format!("Edit {name}", "Retoucher {name}"))),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(6.0))
                        .child(th_text_button(("excerpt-edit-cancel", i), tr("Cancel", "Annuler"), true, th).on_click(move |_, w, cx| cancel(ExcerptEvent::CancelEdit, w, cx)))
                        .child(th_text_button(("excerpt-edit-save", i), tr("Keep edit", "Garder la retouche"), false, th).on_click(move |_, w, cx| save(ExcerptEvent::SaveEdit, w, cx)).test_support()),
                )
                .into_any_element()
        }
        None => preview(("excerpt-preview", i), &e.text, th).into_any_element(),
    };
    div()
        .id(SharedString::from(format!("excerpt-{}", e.id)))
        .role(gpui_kit::Role::ListItem)
        .aria_label(SharedString::from(format!("{name}, {}", details.join(", "))))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .rounded(px(8.0))
        .bg(th.accent)
        .p(px(6.0))
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(4.0))
                .text_size(th.text(size::XS))
                .text_color(th.foreground)
                .child(div().flex_none().text_color(th.muted_fg).child(Icon::new(excerpt_icon(&e.origin)).with_size(th.rem(0.75))))
                .child(div().min_w_0().truncate().child(crate::widgets::overflow_text("excerpt-name", name.clone())))
                .child(div().flex_1().min_w_0().truncate().text_color(th.muted_fg).child(details.join(" · ")))
                .child(div().flex_none().tabular_nums().text_color(th.muted_fg).child(size))
                .child(edit)
                .child(remove),
        )
        .when(e.masked > 0, |d| d.child(notice(("excerpt-masked", i), masked_label(e.masked), th.muted_fg, th)))
        .children(source)
        .child(body)
}

/// La place d'une pièce dans le brouillon et la version des pièces vue par la carte.
#[derive(Clone, Copy)]
struct NotePlace {
    index: usize,
    count: usize,
    version: u64,
}

/// Une note de revue (US10) : fichier, plage et côté, lignes visées, commentaire ; la monter,
/// la descendre, modifier son commentaire, la retirer, ou la rattacher au diff présent quand il a
/// divergé. Chaque commande agit sur cette seule pièce, à la version vue.
#[allow(clippy::too_many_arguments)]
fn note_card(
    place: NotePlace,
    task: &str,
    n: ReviewNote,
    session: Option<&Changes>,
    editing: Option<Entity<TextareaState>>,
    inbox: Entity<ExcerptInbox>,
    on_event: OnExcerpt,
    th: &ThreadTheme,
) -> gpui_kit::AnyElement {
    let NotePlace { index: i, count, version } = place;
    let name = n.path.clone();
    let range = n.range_label();
    // Gardée détachée, ou différente du diff présent : l'envoi attendra un choix explicite.
    let divergence = match session.map(|c| notes::check(&n, c)) {
        Some(Err(d)) => Some(d),
        _ if n.detached => Some(Divergence::OtherVersion),
        _ => None,
    };
    let task_owned = task.to_string();
    let mover = |delta: isize| {
        let (task, id) = (task_owned.clone(), n.id.clone());
        move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
            let scope = DraftScope { profile: current_profile(cx), task: task.clone() };
            let result = DraftsStore::global(cx).update(cx, |d, cx| d.move_piece(&scope, version, &id, delta, cx));
            say_refusal(result, cx);
        }
    };
    let up = (i > 0).then(|| {
        th_icon_button(("note-up", i), Lucide::ArrowUp, tr_format!("Move the note on {name} up", "Monter la note sur {name}"), th)
            .size(th.rem(1.25))
            .on_click(mover(-1))
            .test_support()
    });
    let down = (i + 1 < count).then(|| {
        th_icon_button(("note-down", i), Lucide::ArrowDown, tr_format!("Move the note on {name} down", "Descendre la note sur {name}"), th)
            .size(th.rem(1.25))
            .on_click(mover(1))
            .test_support()
    });
    let (edit_event, edit_id, edit_text) = (on_event.clone(), n.id.clone(), n.comment.clone());
    let edit = th_icon_button(("note-edit", i), Lucide::Pencil, tr_format!("Edit the comment on {name}", "Modifier le commentaire sur {name}"), th)
        .size(th.rem(1.25))
        .on_click(move |_, w, cx| edit_event(ExcerptEvent::Edit { id: edit_id.clone(), text: edit_text.clone(), version }, w, cx))
        .test_support();
    let (remove_task, remove_id) = (task.to_string(), n.id.clone());
    let remove = th_icon_button(("note-remove", i), Lucide::X, tr_format!("Remove the note on {name}", "Retirer la note sur {name}"), th)
        .size(th.rem(1.25))
        .on_click(move |_, _, cx| {
            let result = inbox.update(cx, |b, cx| b.remove(&remove_task, &remove_id, version, cx));
            say_refusal(result, cx);
        })
        .test_support();
    let reattach = divergence.map(|d| {
        let (task, id, changes) = (task.to_string(), n.id.clone(), session.cloned());
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(notice(("note-detached", i), d.message(), th.warning_fg, th).flex_1().test_support())
            .when_some(changes, |row, changes| {
                row.child(
                    th_text_button(("note-reattach", i), tr("Reattach to this diff", "Rattacher à ce diff"), true, th)
                        .on_click(move |_, _, cx| {
                            let scope = DraftScope { profile: current_profile(cx), task: task.clone() };
                            let result = DraftsStore::global(cx).update(cx, |d, cx| d.reattach_note(&scope, version, &id, &changes, cx));
                            say_refusal(result, cx);
                        })
                        .test_support(),
                )
            })
    });
    let body = match editing {
        Some(input) => {
            let (save, cancel) = (on_event.clone(), on_event);
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div().rounded(px(6.0)).bg(th.code_background).px(px(6.0)).text_size(th.text(size::XS))
                        .child(Textarea::new(&input).appearance(false).aria_label(tr_format!("Edit the comment on {name}", "Modifier le commentaire sur {name}"))),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(6.0))
                        .child(th_text_button(("note-edit-cancel", i), tr("Cancel", "Annuler"), true, th).on_click(move |_, w, cx| cancel(ExcerptEvent::CancelEdit, w, cx)))
                        .child(th_text_button(("note-edit-save", i), tr("Keep comment", "Garder le commentaire"), false, th).on_click(move |_, w, cx| save(ExcerptEvent::SaveEdit, w, cx)).test_support()),
                )
                .into_any_element()
        }
        None => notice(("note-comment", i), n.comment.clone(), th.foreground, th).test_support().into_any_element(),
    };
    let state = if divergence.is_some() { tr("needs reattaching", "à rattacher") } else { tr("anchored", "ancrée") };
    div()
        .id(SharedString::from(format!("note-{}", n.id)))
        .role(gpui_kit::Role::ListItem)
        .aria_label(SharedString::from(tr_format!("Review note, {name}, {range}, {state}", "Note de revue, {name}, {range}, {state}")))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .rounded(px(8.0))
        .bg(th.accent)
        .p(px(6.0))
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(4.0))
                .text_size(th.text(size::XS))
                .text_color(th.foreground)
                .child(div().flex_none().text_color(th.muted_fg).child(Icon::new(Lucide::MessageCircle).with_size(th.rem(0.75))))
                .child(div().min_w_0().truncate().child(crate::widgets::overflow_text("note-name", name.clone())))
                .child(div().flex_1().min_w_0().truncate().text_color(th.muted_fg).child(range))
                .children(up)
                .children(down)
                .child(edit)
                .child(remove),
        )
        .when(n.masked > 0, |d| d.child(notice(("note-masked", i), masked_label(n.masked), th.muted_fg, th)))
        .children(reattach)
        .child(preview(("note-excerpt", i), &n.excerpt, th))
        .child(body)
        .test_support()
        .into_any_element()
}

/// La sélection reçue en attente pour le fil `task` : cible, provenance, poids, aperçu, refus
/// éventuel ; « Ajouter » la joint, rien n'entre avant.
#[derive(IntoElement)]
pub struct SelectionProposal {
    task: String,
}

impl SelectionProposal {
    pub fn new(task: impl Into<String>) -> Self {
        Self { task: task.into() }
    }
}

impl RenderOnce for SelectionProposal {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let inbox = ExcerptInbox::global(cx);
        let Some(p) = inbox.read(cx).pending_for(&self.task).cloned() else { return div().into_any_element() };
        let th = ThreadTheme::get(cx);
        let title = AgentsStore::try_global(cx).map(|s| s.read(cx).title_of(&self.task)).unwrap_or_else(|| self.task.clone());
        let others: Vec<(String, String)> = target_choices(cx).into_iter().filter(|(id, _)| *id != self.task).collect();
        let origin = p.capture.as_ref().map(|c| {
            let lines = if c.first_line == c.last_line {
                tr_format!("line {}", "ligne {}", c.first_line)
            } else {
                tr_format!("lines {}–{}", "lignes {} à {}", c.first_line, c.last_line)
            };
            format!("{} · {lines}", c.origin.label())
        });
        let stale = matches!(p.refusal, Some(ExcerptRefusal::StaleVersion { .. } | ExcerptRefusal::OtherProfile { .. }));
        let (add, review, cancel) = (inbox.clone(), inbox.clone(), inbox.clone());
        div()
            .id("selection-proposal")
            .role(gpui_kit::Role::Dialog)
            .aria_label(tr("Add to message", "Ajouter au message"))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .mb(px(8.0))
            .p(px(10.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(th.border)
            .bg(th.card)
            .child(div().th_role(typography::MENU_ITEM, &th).text_color(th.foreground).child(tr_format!("Add to message · {title}", "Ajouter au message · {title}")))
            .when(!others.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.0))
                        .text_size(th.text(size::XS))
                        .text_color(th.muted_fg)
                        .child(tr("Other thread:", "Autre fil :"))
                        .children(others.into_iter().enumerate().map(|(i, (id, name))| {
                            let inbox = inbox.clone();
                            th_text_button(("proposal-target", i), name, true, &th).on_click(move |_, _, cx| inbox.update(cx, |b, cx| b.retarget(&id, cx)))
                        })),
                )
            })
            .when_some(origin, |d, origin| {
                d.child(div().flex().items_center().gap(px(6.0)).text_size(th.text(size::XS)).text_color(th.muted_fg)
                    .child(div().flex_1().min_w_0().truncate().child(origin))
                    .children(p.prepared.as_ref().map(|prep| div().flex_none().tabular_nums().child(excerpt_size_label(prep.bytes, prep.limit)))))
            })
            .children(p.prepared.as_ref().filter(|prep| prep.masked > 0).map(|prep| notice("proposal-masked", masked_label(prep.masked), th.muted_fg, &th)))
            .children(p.prepared.as_ref().filter(|prep| !prep.over()).map(|prep| preview("proposal-preview", &prep.text, &th)))
            .children(p.refusal.as_ref().map(|r| notice("proposal-refusal", r.message(), th.error_fg, &th).test_support()))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(6.0))
                    .child(th_text_button("proposal-cancel", tr("Cancel", "Annuler"), true, &th).on_click(move |_, _, cx| cancel.update(cx, |b, cx| b.cancel(cx))))
                    .when(stale, |d| {
                        d.child(th_text_button("proposal-review", tr("Review again", "Relire"), true, &th).on_click(move |_, _, cx| review.update(cx, |b, cx| b.review_again(cx))))
                    })
                    .when(p.can_add(), |d| {
                        d.child(
                            th_text_button("proposal-add", tr("Add", "Ajouter"), false, &th)
                                .on_click(move |_, _, cx| {
                                    let result = add.update(cx, |b, cx| b.confirm(cx));
                                    if let Err(refusal) = result {
                                        // Le motif reste affiché dans la proposition.
                                        let _ = refusal;
                                    }
                                })
                                .test_support(),
                        )
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::AppContext as _;
    use inser_agents::compose::drafts::{Draft, NEW_DRAFT};
    use inser_agents::compose::storage::{LocalStore, set_local_store};

    fn note() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../e2e/fixtures/note-e2e.txt")
    }

    #[gpui_kit::test]
    fn moving_a_session_while_reading_keeps_the_file_and_blocks_early_send(cx: &mut gpui_kit::TestAppContext) {
        use crate::thread::composer::Composer;
        use gpui_kit::{ExternalPaths, Focusable as _, test::TestWindowExt as _};
        use inser_agents::harness::PermissionMode;
        use inser_agents::persist::{Storage, set_storage};

        let open = |cx: &mut App| {
            gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| Composer::new("a", w, cx))).unwrap()
        };
        let store = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            crate::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.tasks.insert("a".into(), serde_json::from_value(serde_json::json!({
                    "taskId": "a", "repo": "/r", "engine": "codex", "state": "running"
                })).unwrap());
                s.models.insert("codex".into(), vec![]);
                s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Auto);
                s.rpc_protocol = Some(3);
                s
            });
            AgentsStore::set_global(cx, store.clone());
            DraftsStore::global(cx).update(cx, |d, cx| d.set_draft("a", Draft::text("Read this"), cx));
            store
        });
        let (source, old) = cx.update(open);
        cx.run_until_parked();
        cx.update_window(source, |_, w, cx| {
            w.render_frame(cx);
            w.focus(&old.focus_handle(cx), cx);
            let paths = ExternalPaths([note()].into_iter().collect());
            cx.write_to_clipboard(ClipboardItem { entries: vec![ClipboardEntry::ExternalPaths(paths)] });
            w.dispatch_action(Box::new(gpui_kit::base::input::Paste), cx);
        }).unwrap();
        // Comme au détachement, changer de fenêtre avant le prochain passage de l'exécuteur.
        drop(old);
        cx.update_window(source, |_, w, _| w.remove_window()).unwrap();
        let (target, new) = cx.update(open);
        cx.update_window(target, |_, w, cx| {
            w.render_frame(cx);
            w.focus(&new.focus_handle(cx), cx);
            assert!(!cx.new(|cx| Attachments::new(NEW_DRAFT, cx)).read(cx).reading());
            w.press("enter", cx);
            assert!(store.read(cx).queues.is_empty(), "le texte ne doit pas partir sans le fichier");
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(target, |_, w, cx| {
            w.render_frame(cx);
            let file = draft_file("note-e2e.txt", include_bytes!("../../../../e2e/fixtures/note-e2e.txt"));
            assert_eq!(DraftsStore::global(cx).read(cx).draft("a").files.as_slice(), std::slice::from_ref(&file));
            w.press("enter", cx);
            let queue = &store.read(cx).queues["a"].items;
            assert_eq!(queue.len(), 1);
            assert_eq!(queue[0].text, "Read this");
            assert_eq!(queue[0].files, [file]);
        }).unwrap();
    }

    #[gpui_kit::test]
    fn deleting_a_draft_while_reading_does_not_restore_files_into_a_reused_key(cx: &mut gpui_kit::TestAppContext) {
        let files = cx.update(|cx| {
            set_local_store(cx, LocalStore::memory());
            let files = cx.new(|cx| Attachments::new("a", cx));
            files.update(cx, |a, cx| a.add_paths(vec![note()], cx));
            DraftsStore::global(cx).update(cx, |d, cx| {
                assert!(d.drop_draft("a", cx));
                d.set_draft("a", Draft::text("New draft"), cx);
            });
            files
        });
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(!files.read(cx).reading());
            assert_eq!(DraftsStore::global(cx).read(cx).draft("a"), Draft::text("New draft"));
        });
    }

    #[gpui_kit::test]
    fn concurrent_reads_share_the_limit_and_keep_the_original_key(cx: &mut gpui_kit::TestAppContext) {
        use inser_agents::compose::attachments::ATTACHMENT_LIMITS;
        use inser_agents::toasts::ToastsStore;
        // Chaque lot tient seul dans le brouillon. Le deuxième à terminer doit être refusé.
        let count = ATTACHMENT_LIMITS.files / 2 + 1;
        let files = cx.update(|cx| {
            set_local_store(cx, LocalStore::memory());
            let files = cx.new(|cx| Attachments::new(NEW_DRAFT, cx));
            files.update(cx, |a, cx| {
                a.add_paths(vec![note(); count], cx);
                a.add_paths(vec![note(); count], cx);
                a.set_key("a", cx);
                assert!(!a.reading());
                a.set_key(NEW_DRAFT, cx);
                assert!(a.reading());
            });
            files
        });
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(!files.read(cx).reading());
            assert_eq!(files.read(cx).files(cx).len(), count);
            assert!(DraftsStore::global(cx).read(cx).draft("a").files.is_empty());
            assert_eq!(ToastsStore::global(cx).read(cx).items()[0].tone, Tone::Error);
        });
    }

    #[gpui_kit::test]
    fn bash_ignore_les_fichiers_et_preserve_le_collage_de_texte(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            set_local_store(cx, LocalStore::memory());
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store.clone());
            store.update(cx, |s, _| s.bash = true);
            let files = cx.new(|cx| Attachments::new("a", cx));
            let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, vec![1, 2, 3]);
            let image = ClipboardItem { entries: vec![ClipboardEntry::Image(image)] };
            files.update(cx, |a, cx| {
                assert!(!a.paste(&ClipboardItem::new_string("à garder".into()), cx));
                assert!(a.paste(&image, cx));
                a.add_paths(vec![PathBuf::from("non-lu.txt")], cx);
                a.add_files(vec![draft_file("non-lu.txt", b"texte")], cx);
                assert!(!a.reading());
                assert!(a.files(cx).is_empty());
            });
            store.update(cx, |s, _| s.bash = false);
            files.update(cx, |a, cx| {
                assert!(a.paste(&image, cx));
                assert_eq!(a.files(cx).len(), 1);
            });
        });
    }

    fn proof_pieces() -> (DraftFile, DraftFile, DraftFile) {
        use inser_core::backend::preview::proof::{ApngWriter, RgbaImage, encode_png};
        let sheet = draft_file("web-proof-1.md", b"# Web proof 1\n- Errors (1 selected, as observed in the preview):\n  - request GET http://127.0.0.1:3000/api/save?session=*** -> 500\n");
        let image = draft_file("web-proof-1.png", &encode_png(&RgbaImage::filled(8, 6, [9, 9, 9, 255])));
        let mut apng = ApngWriter::new(8, 6, 2);
        apng.push(&RgbaImage::filled(8, 6, [1, 1, 1, 255]), 1_000);
        apng.push(&RgbaImage::filled(8, 6, [2, 2, 2, 255]), 2_000);
        let clip = draft_file("web-proof-1-clip-3s.png", &apng.finish().unwrap());
        (sheet, image, clip)
    }

    /// SC-024 : depuis le vrai compositeur, le clip finalisé se prévisualise dans les puces et se
    /// retire ; le message envoyé ne contient que la fiche et l'image, jamais le clip retiré.
    #[gpui_kit::test]
    fn us24_clip_retire_absent_de_l_envoi_et_apercu_des_pieces(cx: &mut gpui_kit::TestAppContext) {
        use crate::thread::composer::Composer;
        use gpui_kit::{Focusable as _, test::TestWindowExt as _};
        use inser_agents::harness::PermissionMode;
        use inser_agents::persist::{Storage, set_storage};

        let (sheet, image, clip) = proof_pieces();
        let store = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            crate::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.tasks.insert("a".into(), serde_json::from_value(serde_json::json!({
                    "taskId": "a", "repo": "/r", "engine": "codex", "state": "running"
                })).unwrap());
                s.models.insert("codex".into(), vec![]);
                s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Auto);
                s.rpc_protocol = Some(3);
                s
            });
            AgentsStore::set_global(cx, store.clone());
            let mut draft = Draft::text("Regression on Save");
            draft.files = vec![sheet.clone(), image.clone(), clip.clone()];
            DraftsStore::global(cx).update(cx, |d, cx| d.set_draft("a", draft, cx));
            store
        });
        let observed = Rc::new(std::cell::RefCell::new(None));
        let capture = observed.clone();
        let _watch = cx.update(|cx| cx.observe_new::<crate::widgets::painted::Still>(move |_, _, cx| {
            *capture.borrow_mut() = Some(cx.weak_entity());
        }));
        let (window, composer) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| Composer::new("a", w, cx))).unwrap());
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find(("preview-attached", 0usize)).is_none(), "la fiche n'a pas d'aperçu d'image");
            assert_eq!(w.find(("preview-attached", 2usize)).label(), Some("Preview web-proof-1-clip-3s.png"));
            w.click(("preview-attached", 2usize), cx);
            w.render_frame(cx);
            assert_eq!(w.find("attached-preview-panel").label(), Some("web-proof-1-clip-3s.png · recording, 2 frames, first frame shown"));
        }).unwrap();
        cx.run_until_parked();
        let source = std::sync::Arc::new(gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, data_url_bytes(&clip.content).unwrap()));
        let texture = cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let texture = observed.borrow().as_ref().unwrap().upgrade().unwrap().read(cx).texture();
            assert!(w.has_image_atlas_entry(&texture));
            w.click(("remove", 2usize), cx);
            w.render_frame(cx);
            assert!(w.try_find("attached-preview-panel").is_none(), "l'aperçu part avec la pièce");
            w.focus(&composer.focus_handle(cx), cx);
            w.press("enter", cx);
            let queue = &store.read(cx).queues["a"].items;
            assert_eq!(queue.len(), 1);
            assert_eq!(queue[0].text, "Regression on Save");
            assert_eq!(queue[0].files, [sheet.clone(), image.clone()]);
            assert!(queue[0].files.iter().all(|f| !f.name.contains("clip")));
            texture
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            assert!(!w.has_image_atlas_entry(&texture));
            assert!(!source.is_asset_cached(cx));
            assert!(observed.borrow().as_ref().unwrap().upgrade().is_none());
        })
        .unwrap();
    }

    /// US24 : l'ajout d'une preuve vise le brouillon exact ; un fil, un brouillon ou une version
    /// changés, Bash ou les limites refusent l'ajout sans rien écrire.
    #[gpui_kit::test]
    fn us24_ajout_d_une_preuve_au_brouillon_exact(cx: &mut gpui_kit::TestAppContext) {
        let (sheet, image, _) = proof_pieces();
        cx.update(|cx| {
            set_local_store(cx, LocalStore::memory());
            DraftsStore::global(cx).update(cx, |d, cx| d.set_draft("a", Draft::text("texte"), cx));
            let dest = draft_destination("a", cx);
            assert_eq!(dest.task, "a");
            assert_eq!(attach_proof_files("a", &dest, vec![sheet.clone(), image.clone()], cx), Ok(()));
            assert_eq!(draft_file_names("a", cx), ["web-proof-1.md", "web-proof-1.png"]);
            // Même version déjà présente, autre fil : refus, rien n'est écrit.
            assert_eq!(attach_proof_files("a", &dest, vec![sheet.clone()], cx), Err(ProofRefusal::DestinationChanged));
            let other = Destination { task: "b".into(), ..dest.clone() };
            assert_eq!(attach_proof_files("a", &other, vec![image.clone()], cx), Err(ProofRefusal::DestinationChanged));
            // Brouillon envoyé (vidé) puis réécrit : la destination doit être reconfirmée.
            DraftsStore::global(cx).update(cx, |d, cx| {
                d.set_draft("a", Draft::default(), cx);
                d.set_draft("a", Draft::text("nouveau"), cx);
            });
            let renamed = draft_file("web-proof-2.md", b"x");
            assert_eq!(attach_proof_files("a", &dest, vec![renamed.clone()], cx), Err(ProofRefusal::DestinationChanged));
            assert_ne!(draft_destination("a", cx), dest);
            // Bash : texte seul.
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store.clone());
            let fresh = draft_destination("a", cx);
            store.update(cx, |s, _| s.bash = true);
            assert_eq!(attach_proof_files("a", &fresh, vec![renamed.clone()], cx), Err(ProofRefusal::TextOnly));
            store.update(cx, |s, _| s.bash = false);
            // Limites relues à l'ajout.
            let many: Vec<DraftFile> = (0..21).map(|i| draft_file(&format!("web-proof-{}.md", i + 10), b"x")).collect();
            assert!(matches!(attach_proof_files("a", &fresh, many, cx), Err(ProofRefusal::Limit(_))));
            assert!(DraftsStore::global(cx).read(cx).draft("a").files.is_empty());
            assert_eq!(attach_proof_files("a", &fresh, vec![renamed], cx), Ok(()));
            // Sans réglage, un enregistrement n'est pas admis.
            assert_eq!(proof_media_support(cx), MediaSupport::default());
            set_proof_media_support(cx, MediaSupport { clip: true });
            assert!(proof_media_support(cx).clip);
        });
    }

    #[test]
    fn collage_d_une_image_et_de_fichiers() {
        let item = ClipboardItem::new_string("texte".into());
        assert_eq!(pasted(&item), (vec![], vec![]));
        let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, vec![1, 2, 3]);
        let item = ClipboardItem { entries: vec![ClipboardEntry::Image(image)] };
        let (paths, images) = pasted(&item);
        assert!(paths.is_empty());
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].name, "image.png");
        assert_eq!(images[0].size, 3);
        assert!(images[0].content.starts_with("data:image/png;base64,"));
    }
}
