//! Les images créées par l'agent, sous la réponse qui les nomme (`inser_agents::thread::images`).
//! Lues une fois par réponse dans le dossier de la session, sur cette machine seulement ; un
//! fichier réécrit plus tard ne change pas l'image d'une réponse passée.
//! La capture d'une fenêtre consentie, avant son ajout au brouillon (US25), est dans [`capture`].

pub mod capture;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, EventEmitter, Global, Image, ImageFormat, ImageSource,
    InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, Task, div, img, px, relative,
};
use inser_agents::harness::{ImageRef, JournalCall, harness_client};
use inser_agents::review::terminals::folder_of;
use inser_agents::store::AgentsStore;
use inser_agents::thread::images::{FoundImage, Kind, MAX_IMAGES, Piece, image_names, read_image, read_shown, split_images, svg_for_display};
use inser_agents::thread::rows::AssistantRow;
use inser_agents::toasts::{ToastOptions, Tone, toast};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::core::CoreHandle;
use inser_ui::primitives::Lucide;

use super::parts::th_icon_button;
use crate::theme::{CONTENT_MAX_REM, ThreadTheme};

/// La hauteur d'une image du fil, et sa largeur sans agrandir une petite image.
const MAX_HEIGHT: f32 = 360.0;
const MAX_WIDTH: f32 = 560.0;
/// Un schéma (SVG large) prend toute la colonne du fil, agrandi au besoin : il reste net.
const DIAGRAM_MIN_WIDTH: f32 = 400.0;
const DIAGRAM_WIDTH: f32 = CONTENT_MAX_REM * 16.0 - 8.0;
const DIAGRAM_MAX_HEIGHT: f32 = 900.0;
/// La police de l'interface, sous le nom que lui donne le moteur SVG.
const SVG_FONT: Option<&str> = if cfg!(target_os = "macos") { Some("System Font") } else { None };
/// En dessous, les deux boutons couvriraient l'image : ils se posent à côté d'elle.
const BUTTONS_INSIDE: (f32, f32) = (120.0, 64.0);
const IMAGE_GROUP: &str = "th-shown-image";

/// Les images d'une réponse viennent d'être lues : sa ligne change de hauteur.
pub struct ImagesRead {
    pub task_id: String,
    pub row: String,
}

#[derive(Clone)]
pub struct Shown {
    /// Le chemin tel que la réponse l'écrit ; `None` : une image que l'agent s'est montrée.
    asked: Option<String>,
    name: SharedString,
    path: PathBuf,
    source: Arc<Image>,
    /// Le fichier, quand ce qui est dessiné en diffère (SVG).
    original: Option<Arc<Vec<u8>>>,
    dimensions: (usize, usize),
    width: f32,
    height: f32,
}

impl Shown {
    pub fn name(&self) -> &SharedString {
        &self.name
    }

    pub fn dimensions(&self) -> (usize, usize) {
        self.dimensions
    }

    pub fn source(&self) -> ImageSource {
        ImageSource::Image(self.source.clone())
    }

    pub fn save(&self, cx: &mut App) {
        save_as(&self.name, self.source.clone(), self.original.clone(), cx);
    }

    pub fn reveal(&self, cx: &mut App) {
        self.with_path(cx, |path, cx| cx.reveal_path(path));
    }

    pub fn open(&self, cx: &mut App) {
        self.with_path(cx, |path, cx| cx.open_with_system(path));
    }

    fn with_path(&self, cx: &mut App, f: impl FnOnce(&Path, &mut App)) {
        if self.path.is_file() {
            f(&self.path, cx);
        } else {
            error(tr("This file no longer exists. You can still save the image.", "Ce fichier n’existe plus. Tu peux encore enregistrer l’image.").into(), cx);
        }
    }
}

/// Par session puis par réponse (`key`) ; vide pendant la lecture, ou sans image.
#[derive(Default)]
pub struct ThreadImages {
    rows: HashMap<String, HashMap<String, Vec<Shown>>>,
}

struct GlobalImages(Entity<ThreadImages>);
impl Global for GlobalImages {}
impl EventEmitter<ImagesRead> for ThreadImages {}

/// Le dossier où travaille la session, s'il est sur cette machine.
fn local_folder(task_id: &str, cx: &mut App) -> Task<Option<String>> {
    // Un harness joint à distance nomme des dossiers d'une autre machine.
    if !cx.has_global::<CoreHandle>() {
        return Task::ready(None);
    }
    let store = AgentsStore::global(cx);
    if !store.read(cx).is_bash() {
        let folder = folder_of(task_id, cx);
        return cx.spawn(async move |_| folder.await.ok());
    }
    if store.read(cx).bash_paths_remote() {
        return Task::ready(None);
    }
    // Bash le dit à chaque tour ; sans projet, le dépôt de la session est vide.
    let call = JournalCall { limit: 1, kind: Some("turn.started".into()), task_id: Some(task_id.into()), ..Default::default() };
    let read = harness_client(cx).journal(call);
    cx.spawn(async move |_| {
        let events = read.await.ok()?;
        events.first()?.payload.get("repo")?.as_str().filter(|f| !f.is_empty()).map(str::to_string)
    })
}

/// Une réponse et les images montrées avant elle : elles changent tant que le tour continue.
fn key(row: &AssistantRow) -> String {
    let shown: String = row.shown.iter().map(|i| format!(" {}", i.sha256)).collect();
    format!("{}:{}{shown}", row.id, row.ts)
}

fn shown((asked, found): (Option<String>, FoundImage)) -> Shown {
    let format = match found.kind {
        Kind::Png => ImageFormat::Png,
        Kind::Jpeg => ImageFormat::Jpeg,
        Kind::Gif => ImageFormat::Gif,
        Kind::Webp => ImageFormat::Webp,
        Kind::Svg => ImageFormat::Svg,
    };
    let (w, h) = (found.width as f32, found.height as f32);
    let svg = found.kind == Kind::Svg;
    let scale = if svg && w >= DIAGRAM_MIN_WIDTH {
        (DIAGRAM_WIDTH / w).min(DIAGRAM_MAX_HEIGHT / h)
    } else {
        (MAX_WIDTH / w).min(MAX_HEIGHT / h).min(1.0)
    };
    let (width, height) = ((w * scale).max(1.0), (h * scale).max(1.0));
    let (drawn, original) = match svg {
        true => (svg_for_display(&found.bytes, width, height, SVG_FONT), Some(Arc::new(found.bytes))),
        false => (found.bytes, None),
    };
    Shown {
        asked, name: found.name.into(), path: found.path, source: Arc::new(Image::from_bytes(format, drawn)),
        original, dimensions: (found.width, found.height), width, height,
    }
}

impl ThreadImages {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(found) = cx.try_global::<GlobalImages>() {
            return found.0.clone();
        }
        let images = cx.new(|_| Self::default());
        cx.set_global(GlobalImages(images.clone()));
        images
    }

    /// Lit, la première fois que la réponse `row` s'affiche, les images qu'elle nomme ; à défaut
    /// d'en trouver, les dernières que l'agent s'est montrées pendant le tour.
    fn load(&mut self, task_id: &str, row: &AssistantRow, cx: &mut Context<Self>) {
        let key = key(row);
        let rows = self.rows.entry(task_id.to_string()).or_default();
        if rows.contains_key(&key) {
            return;
        }
        rows.insert(key.clone(), Vec::new());
        let names = image_names(&row.text);
        if (names.is_empty() && row.shown.is_empty()) || !cx.has_global::<CoreHandle>() {
            return;
        }
        let folder = if names.is_empty() { Task::ready(None) } else { local_folder(task_id, cx) };
        let seen: Vec<ImageRef> = row.shown[row.shown.len().saturating_sub(MAX_IMAGES)..].to_vec();
        let (task_id, row) = (task_id.to_string(), row.id.clone());
        cx.spawn(async move |this, cx| {
            let folder = folder.await;
            let read = cx.background_executor().spawn(async move {
                let named = folder.map(|folder| names.into_iter().filter_map(|name| read_image(Path::new(&folder), &name).map(|found| (Some(name), found))).collect::<Vec<_>>());
                let found = named.filter(|n| !n.is_empty()).unwrap_or_else(|| seen.iter().filter_map(read_shown).map(|found| (None, found)).collect());
                found.into_iter().map(shown).collect::<Vec<_>>()
            });
            let found = read.await;
            if found.is_empty() {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                this.rows.entry(task_id.clone()).or_default().insert(key, found);
                cx.emit(ImagesRead { task_id, row });
                cx.notify();
            });
        })
        .detach();
    }
}

/// Le dossier proposé pour enregistrer : Téléchargements, sinon le dossier personnel.
fn save_folder() -> PathBuf {
    let home = std::env::home_dir().unwrap_or_default();
    let downloads = home.join("Downloads");
    if downloads.is_dir() { downloads } else { home }
}

/// Enregistre l'image telle que le fil la montre, même si l'agent a réécrit ou supprimé le fichier.
fn save_as(name: &str, source: Arc<Image>, original: Option<Arc<Vec<u8>>>, cx: &mut App) {
    let chosen = cx.prompt_for_new_path(&save_folder(), Some(name));
    cx.spawn(async move |cx| {
        let failed = match chosen.await {
            Ok(Ok(Some(to))) => cx.background_executor().spawn(async move { std::fs::write(&to, original.as_deref().unwrap_or(&source.bytes)) }).await.err().map(|e| e.to_string()),
            Ok(Err(e)) => Some(e.to_string()),
            // Annulé.
            Ok(Ok(None)) | Err(_) => None,
        };
        if let Some(e) = failed {
            cx.update(|cx| error(tr_format!("Unable to save the image: {e}", "Enregistrement de l’image impossible : {e}"), cx));
        }
    })
    .detach();
}

fn error(text: String, cx: &mut App) {
    toast(cx, text, Tone::Error, ToastOptions::default());
}

pub fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        tr("Show in Finder", "Afficher dans le Finder")
    } else if cfg!(target_os = "windows") {
        tr("Show in Explorer", "Afficher dans l’Explorateur")
    } else {
        tr("Show in folder", "Afficher dans le dossier")
    }
}

/// Ce que montre une réponse, de haut en bas.
pub enum Part {
    Text(String),
    Images(AnyElement),
}

/// Le fil et la fiche partagent une seule lecture et les mêmes originaux, même après réécriture.
pub fn answer_images(task_id: &str, row: &AssistantRow, cx: &mut App) -> Vec<Shown> {
    if AgentsStore::global(cx).read(cx).bash_paths_remote() {
        return Vec::new();
    }
    let images = ThreadImages::global(cx);
    let known = images.read(cx).rows.get(task_id).and_then(|rows| rows.get(&key(row))).cloned();
    known.unwrap_or_else(|| {
        images.update(cx, |images, cx| images.load(task_id, row, cx));
        Vec::new()
    })
}

/// La réponse `row` et ses images : celles seules sur leur ligne à leur place, les autres dessous.
pub fn answer_parts(task_id: &str, row: &AssistantRow, th: &ThreadTheme, cx: &mut App) -> Vec<Part> {
    let known = answer_images(task_id, row, cx);
    if known.is_empty() {
        return vec![Part::Text(row.text.clone())];
    }
    let place = |path: &str| known.iter().position(|i| i.asked.as_deref() == Some(path));
    let mut placed = vec![];
    let mut parts = vec![];
    for piece in split_images(&row.text, |path| place(path).is_some()) {
        match piece {
            Piece::Text(text) => parts.push(Part::Text(text)),
            // Nommée deux fois : une seule image, la première.
            Piece::Image(path) => {
                if let Some(i) = place(&path).filter(|i| !placed.contains(i)) {
                    placed.push(i);
                    parts.push(Part::Images(gallery(&row.id, vec![(i, known[i].clone())], th)));
                }
            }
        }
    }
    let rest: Vec<(usize, Shown)> = known.into_iter().enumerate().filter(|(i, _)| !placed.contains(i)).collect();
    if !rest.is_empty() {
        parts.push(Part::Images(gallery(&row.id, rest, th)));
    }
    parts
}

fn gallery(row: &str, images: Vec<(usize, Shown)>, th: &ThreadTheme) -> AnyElement {
    let border = th.border;
    div()
        .my(px(8.0))
        .flex()
        .flex_wrap()
        .gap(px(8.0))
        .children(images.into_iter().map(|(i, image)| {
            let name = image.name.clone();
            let label: SharedString = tr_format!("Image {name}", "Image {name}").into();
            let tip: SharedString = tr_format!("{name} · Click to open", "{name} · Cliquer pour ouvrir").into();
            let inside = image.width >= BUTTONS_INSIDE.0 && image.height >= BUTTONS_INSIDE.1;
            let (saved, shown) = (image.clone(), image.clone());
            let buttons = div()
                .flex()
                .flex_none()
                .gap(px(2.0))
                .p(px(2.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(border)
                .bg(th.popover)
                .opacity(0.0)
                .group_hover(IMAGE_GROUP, |s| s.opacity(1.0))
                .when(inside, |d| d.absolute().top(px(8.0)).right(px(8.0)))
                .child(
                    th_icon_button(
                        th,
                        ElementId::Name(format!("th-shown-save-{row}-{i}").into()),
                        Lucide::Download,
                        tr("Save as…", "Enregistrer sous…"),
                        move |_, _, cx| saved.save(cx),
                    )
                    .test_support(),
                )
                .child(
                    th_icon_button(
                        th,
                        ElementId::Name(format!("th-shown-reveal-{row}-{i}").into()),
                        Lucide::FolderOpen,
                        reveal_label(),
                        move |_, _, cx| shown.reveal(cx),
                    )
                    .test_support(),
                );
            let picture = div()
                .id(ElementId::Name(format!("th-shown-{row}-{i}").into()))
                .role(gpui_kit::Role::Button)
                .aria_label(label)
                .max_w_full()
                .w(px(image.width))
                // La hauteur suit la largeur quand le volet est plus étroit que l'image.
                .map(|mut d| {
                    d.style().aspect_ratio = Some(image.width / image.height);
                    d
                })
                .rounded(px(12.0))
                .overflow_hidden()
                .border_1()
                .border_color(border)
                .cursor_pointer()
                .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                .child(img(image.source()).size_full().max_w(relative(1.0)).object_fit(ObjectFit::Contain).rounded(px(11.0)))
                .on_click(move |_, _, cx| image.open(cx))
                .test_support();
            // À côté du dessin et non dedans : un clic sur un bouton n'ouvre pas l'image.
            div().group(IMAGE_GROUP).relative().max_w_full().flex().items_start().gap(px(6.0)).child(picture).child(buttons)
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    fn ani_fermer_la_piece_preserve_les_galeries_des_deux_fenetres(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::compose::attachments::draft_file;
        use inser_core::backend::preview::proof::{RgbaImage, encode_png};

        struct Reader(Shown);
        impl gpui_kit::Render for Reader {
            fn render(&mut self, _: &mut gpui_kit::Window, cx: &mut Context<Self>) -> impl IntoElement {
                let file = draft_file("web-proof-1.png", self.0.source.bytes());
                div().flex().flex_col().size_full()
                    .child(gallery("answer", vec![(0, self.0.clone())], &ThreadTheme::get(cx)))
                    .child(crate::thread::attachments::AttachmentChips::new(vec![file], false, |_, _, _| {}))
            }
        }

        let image = shown((None, FoundImage {
            name: "answer.png".into(), path: PathBuf::new(), kind: Kind::Png, width: 120, height: 80,
            bytes: encode_png(&RgbaImage::filled(120, 80, [30, 80, 120, 255])),
        }));
        let [a, b] = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            std::array::from_fn(|_| gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| Reader(image.clone()))).unwrap().0)
        });
        cx.run_until_parked();
        let texture = cx.update_window(a, |_, w, cx| {
            w.render_frame(cx);
            let texture = image.source.clone().get_render_image(w, cx).unwrap();
            assert!(w.has_image_atlas_entry(&texture));
            w.click(("preview-attached", 0usize), cx);
            texture
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(b, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.has_image_atlas_entry(&texture));
        }).unwrap();
        cx.update_window(a, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("attached-preview-panel").is_some());
            w.click(("preview-attached", 0usize), cx);
            w.render_frame(cx);
            assert!(w.try_find("attached-preview-panel").is_none());
        }).unwrap();
        cx.run_until_parked();
        for window in [b, a] {
            cx.update_window(window, |_, w, cx| {
                assert!(w.has_image_atlas_entry(&texture), "texture de la galerie évincée");
                assert!(image.source.is_asset_cached(cx));
            }).unwrap();
        }
    }

    #[gpui_kit::test]
    fn enregistrer_garde_le_svg_original_et_ses_dimensions_apres_suppression(cx: &mut gpui_kit::TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("original.svg");
        let saved = folder.path().join("copie.svg");
        let bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1200" height="800"><circle r="12"/></svg>"#;
        std::fs::write(&path, bytes).unwrap();
        let image = shown((None, read_image(folder.path(), "original.svg").unwrap()));
        assert_eq!(image.name().as_ref(), "original.svg");
        assert_eq!(image.dimensions(), (1200, 800));
        assert_ne!(image.width, 1200.);
        std::fs::remove_file(&path).unwrap();
        cx.update(|cx| image.save(cx));
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(|_| None);
        cx.run_until_parked();
        assert!(!saved.exists());
        cx.update(|cx| image.save(cx));
        cx.simulate_new_path_selection(|_| Some(saved.clone()));
        cx.run_until_parked();
        assert_eq!(std::fs::read(saved).unwrap(), bytes);
    }
}
