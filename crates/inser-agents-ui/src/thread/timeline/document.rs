//! US47 · T247 · Ouvrir depuis son message la version de document qu'il a produite.
//!
//! Sous chaque message d'origine, le fil propose « Ouvrir le document · vN » pour chaque version
//! de document lisible née de ce message. Le document s'ouvre à sa place dans le fil, en
//! [`DocumentView`] de hauteur fixe ; une version incompatible ou abîmée s'ouvre en repli
//! statique avec son diagnostic. Le fil n'invente aucun accès : sans bibliothèque attachée
//! ([`ThreadDocuments::attach`]), rien n'est proposé.
//!
//! Contrat de raccord : la fiche qui tient une `LibrarySession` prête (bibliothèque de la
//! session, `session_panel/dashboard/library.rs`) appelle
//! `ThreadDocuments::global(cx).update(cx, |d, cx| d.attach(task_id, session, cx))`, puis
//! `detach` quand le projet ou le profil change. Les demandes transmises par un lecteur sortent
//! en [`ThreadDocumentsEvent::Handoff`] : un message ordinaire, à proposer dans le compositeur de
//! la session ; l'action reste soumise aux autorisations habituelles. Rien n'est écrit dans la
//! bibliothèque.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, Global, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Window, div, px,
};
use inser_agents::review::files::document::{DocumentLink, Opening, default_exports_root, links_for_thread, open_version};
use inser_agents::review::files::library::LibrarySession;
use inser_agents::review::tabs::document::Handoff;
use inser_core::i18n::tr;
use inser_core::store::document_export::EXPORTS_DIR;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::control::{Control, ControlStyle as _};
use inser_ui::primitives::focus_ring_bordered;
use inser_ui::typography::{self, Typography as _, size};

use crate::review::files_tab::document::{DocumentEvent, DocumentView};
use crate::theme::ThreadTheme;

/// Hauteur d'un document ouvert dans le fil (il défile à l'intérieur).
pub const OPEN_HEIGHT: f32 = 460.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadDocumentsEvent {
    /// Les liens ou un document ouvert de `task_id` ont changé (`message` : la ligne à remesurer).
    Changed { task_id: String, message: Option<String> },
    /// Un lecteur a transmis une demande : un message ordinaire pour la session `task_id`.
    Handoff { task_id: String, handoff: Handoff },
}

enum Shown {
    Loading,
    /// La vue et l'abonnement qui relaie ses demandes transmises.
    Ready { view: Entity<DocumentView>, _relay: Subscription },
    Failed(String),
}

struct Source {
    session: LibrarySession,
    serial: u64,
}

/// Les versions de document rattachées aux messages des fils, et celles ouvertes.
#[derive(Default)]
pub struct ThreadDocuments {
    sources: HashMap<String, Source>,
    links: HashMap<String, BTreeMap<String, Vec<DocumentLink>>>,
    /// (session, message) → (version ouverte, vue).
    open: HashMap<(String, String), (String, Shown)>,
    serial: u64,
}

impl EventEmitter<ThreadDocumentsEvent> for ThreadDocuments {}

struct ThreadDocumentsGlobal(Entity<ThreadDocuments>);
impl Global for ThreadDocumentsGlobal {}

impl ThreadDocuments {
    pub fn global(cx: &mut App) -> Entity<ThreadDocuments> {
        if cx.try_global::<ThreadDocumentsGlobal>().is_none() {
            let d = cx.new(|_| ThreadDocuments::default());
            cx.set_global(ThreadDocumentsGlobal(d));
        }
        cx.global::<ThreadDocumentsGlobal>().0.clone()
    }

    pub fn try_global(cx: &App) -> Option<Entity<ThreadDocuments>> {
        cx.try_global::<ThreadDocumentsGlobal>().map(|g| g.0.clone())
    }

    /// Rattache la bibliothèque de la session `task_id` (lecture seule) et relit ses liens.
    pub fn attach(&mut self, task_id: &str, session: LibrarySession, cx: &mut Context<Self>) {
        self.serial += 1;
        let serial = self.serial;
        self.sources.insert(task_id.to_owned(), Source { session: session.clone(), serial });
        let task = task_id.to_owned();
        let read = cx.background_executor().spawn({
            let task = task.clone();
            async move { links_for_thread(&session, &task) }
        });
        cx.spawn(async move |this, cx| {
            let links = read.await;
            let _ = this.update(cx, |this, cx| {
                // Une autre bibliothèque a été rattachée entre-temps : ces liens sont périmés.
                if this.sources.get(&task).is_none_or(|s| s.serial != serial) {
                    return;
                }
                match links {
                    Ok(links) => _ = this.links.insert(task.clone(), links),
                    Err(_) => {
                        // Accès retiré ou bibliothèque illisible : plus rien n'est proposé.
                        this.links.remove(&task);
                        this.open.retain(|(t, _), _| t != &task);
                    }
                }
                cx.emit(ThreadDocumentsEvent::Changed { task_id: task, message: None });
                cx.notify();
            });
        })
        .detach();
    }

    /// Retire la bibliothèque de `task_id` : liens et documents ouverts disparaissent.
    pub fn detach(&mut self, task_id: &str, cx: &mut Context<Self>) {
        let had = self.sources.remove(task_id).is_some() | self.links.remove(task_id).is_some();
        self.open.retain(|(t, _), _| t != task_id);
        if had {
            cx.emit(ThreadDocumentsEvent::Changed { task_id: task_id.to_owned(), message: None });
            cx.notify();
        }
    }

    pub fn links(&self, task_id: &str, message: &str) -> &[DocumentLink] {
        self.links.get(task_id).and_then(|l| l.get(message)).map_or(&[], Vec::as_slice)
    }

    /// La version ouverte sous `message`, s'il y en a une.
    pub fn opened(&self, task_id: &str, message: &str) -> Option<&str> {
        self.open.get(&(task_id.to_owned(), message.to_owned())).map(|(v, _)| v.as_str())
    }

    pub fn view(&self, task_id: &str, message: &str) -> Option<Entity<DocumentView>> {
        match self.open.get(&(task_id.to_owned(), message.to_owned())) {
            Some((_, Shown::Ready { view, .. })) => Some(view.clone()),
            _ => None,
        }
    }

    fn changed(&self, task_id: &str, message: &str, cx: &mut Context<Self>) {
        cx.emit(ThreadDocumentsEvent::Changed { task_id: task_id.to_owned(), message: Some(message.to_owned()) });
        cx.notify();
    }

    /// Ouvre la version `link` sous `message`, ou la referme si elle y est déjà ouverte.
    pub fn toggle(&mut self, task_id: &str, message: &str, link: &DocumentLink, window: &mut Window, cx: &mut Context<Self>) {
        let key = (task_id.to_owned(), message.to_owned());
        if self.open.get(&key).is_some_and(|(v, _)| v == link.version.as_str()) {
            self.open.remove(&key);
            self.changed(task_id, message, cx);
            return;
        }
        let Some(source) = self.sources.get(task_id) else { return };
        let session = source.session.clone();
        let reader = session.who().as_str().to_owned();
        let version = link.version.clone();
        self.open.insert(key.clone(), (version.as_str().to_owned(), Shown::Loading));
        self.changed(task_id, message, cx);
        let read = cx.background_executor().spawn(async move { open_version(&session, &version) });
        let wanted = link.version.as_str().to_owned();
        cx.spawn_in(window, async move |this, cx| {
            let opened = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Refermé ou remplacé pendant la lecture : rien à montrer.
                if this.open.get(&key).is_none_or(|(v, s)| v != &wanted || !matches!(s, Shown::Loading)) {
                    return;
                }
                let shown = match opened {
                    Ok(opening) => {
                        let view = cx.new(|cx| {
                            let mut v = DocumentView::new(reader, Arc::new(opening), window, cx);
                            // Repli de « Enregistrer l’export… » : le dossier privé du profil sous les
                            // données de l’application, jamais un chemin venu du document.
                            v.set_exports_root(default_exports_root());
                            v
                        });
                        let task = key.0.clone();
                        let sub = cx.subscribe(&view, move |_, _, e: &DocumentEvent, cx| {
                            let DocumentEvent::Handoff(h) = e;
                            cx.emit(ThreadDocumentsEvent::Handoff { task_id: task.clone(), handoff: h.clone() });
                        });
                        Shown::Ready { view, _relay: sub }
                    }
                    Err(e) => Shown::Failed(e.to_string()),
                };
                this.open.insert(key.clone(), (wanted, shown));
                this.changed(&key.0, &key.1, cx);
            });
        })
        .detach();
    }
}

fn link_button(id: SharedString, label: String, on: bool, task: String, message: String, link: DocumentLink, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    Button::new(id)
        .accessibility_label(label.clone())
        .focus_visible(move |d| d.shadow(vec![focus_ring_bordered(t.accent)]))
        .flex_none()
        .flex()
        .items_center()
        .control(Control::LG, (26.0, 6.0), cx)
        .border_1()
        .border_color(if on { t.accent } else { t.hairline })
        .px(px(10.0))
        .text_role(typography::BUTTON_SM, cx)
        .text_color(t.fg_soft)
        .cursor_pointer()
        .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
        .on_click(move |_, window, cx| {
            let docs = ThreadDocuments::global(cx);
            docs.update(cx, |d, cx| d.toggle(&task, &message, &link, window, cx));
        })
        .child(label)
        .into_any_element()
}

/// Ce que le fil montre sous le message `message` : ses documents et celui ouvert. `None` sans
/// bibliothèque attachée ou sans document né de ce message.
pub fn message_documents(task_id: &str, message: &str, th: &ThreadTheme, cx: &mut App) -> Option<AnyElement> {
    let docs = ThreadDocuments::try_global(cx)?;
    let d = docs.read(cx);
    let links = d.links(task_id, message).to_vec();
    if links.is_empty() {
        return None;
    }
    let t = *cx.tokens();
    let opened = d.opened(task_id, message).map(str::to_owned);
    let shown: Option<AnyElement> = match d.open.get(&(task_id.to_owned(), message.to_owned())) {
        None => None,
        Some((_, Shown::Loading)) => Some(div().text_size(typography::scaled(size::XS, cx)).text_color(t.fg_faint).child(tr("Opening document…", "Ouverture du document…")).into_any_element()),
        Some((_, Shown::Failed(e))) => Some(
            div()
                .id(SharedString::from(format!("thread-doc-error-{message}")))
                .role(gpui_kit::Role::Label)
                .aria_label(e.clone())
                .text_size(typography::scaled(size::XS, cx))
                .text_color(t.diag_error)
                .child(e.clone())
                .test_support()
                .into_any_element(),
        ),
        Some((_, Shown::Ready { view, .. })) => Some(
            div().h(px(OPEN_HEIGHT)).flex().flex_col().rounded(px(8.0)).border_1().border_color(t.hairline).overflow_hidden().child(view.clone()).into_any_element(),
        ),
    };
    let buttons: Vec<AnyElement> = links
        .iter()
        .enumerate()
        .map(|(i, link)| {
            let on = opened.as_deref() == Some(link.version.as_str());
            let n = link.number;
            let label = if on { tr_format!("Close document · v{n}", "Fermer le document · v{n}") } else { tr_format!("Open document · v{n}", "Ouvrir le document · v{n}") };
            link_button(SharedString::from(format!("thread-doc-{message}-{i}")), label, on, task_id.to_owned(), message.to_owned(), link.clone(), cx)
        })
        .collect();
    Some(
        div()
            .id(SharedString::from(format!("thread-docs-{message}")))
            .role(gpui_kit::Role::Group)
            .aria_label(tr("Documents from this message", "Documents issus de ce message"))
            .mt(th.rem(0.375))
            .px(px(4.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(div().flex().flex_wrap().gap(px(6.0)).children(buttons))
            .children(shown)
            .test_support()
            .into_any_element(),
    )
}

/// Variable du binaire isolé : un dossier neuf où préparer la bibliothèque de recette.
pub const FIXTURE_ENV: &str = "INSER_DOCUMENT_FIXTURE";
/// Facultatives : la session et le message simulés auxquels rattacher le rapport.
pub const FIXTURE_TASK_ENV: &str = "INSER_DOCUMENT_FIXTURE_TASK";
pub const FIXTURE_MESSAGE_ENV: &str = "INSER_DOCUMENT_FIXTURE_MESSAGE";

/// Recette US47 (binaire isolé seulement) : prépare la bibliothèque synthétique dans le dossier
/// neuf `INSER_DOCUMENT_FIXTURE`, la rattache à la session simulée choisie et ouvre trois
/// fenêtres : le rapport pour chacun des deux lecteurs, et sa version 2 incompatible. Le repli
/// de « Enregistrer l’export… » y vise `INSER_DOCUMENT_FIXTURE/exports/<profil>/`, jamais le
/// dossier de données réel.
pub fn install_fixture(cx: &mut App) -> Result<(), String> {
    use inser_agents::review::files::document::fixture;
    let Some(root) = std::env::var_os(FIXTURE_ENV).map(PathBuf::from) else { return Ok(()) };
    let task = std::env::var(FIXTURE_TASK_ENV).unwrap_or_else(|_| fixture::TASK.into());
    let message = std::env::var(FIXTURE_MESSAGE_ENV).unwrap_or_else(|_| fixture::MESSAGE.into());
    let s = fixture::seed_for(&root, &task, &message).map_err(|e| e.to_string())?;
    let docs = ThreadDocuments::global(cx);
    docs.update(cx, |d, cx| d.attach(&task, s.owner.clone(), cx));
    for (session, version) in [(&s.owner, &s.report.id), (&s.reader, &s.report.id), (&s.owner, &s.incompatible.id)] {
        let opening: Opening = open_version(session, version).map_err(|e| e.to_string())?;
        let reader = session.who().as_str().to_owned();
        let options = gpui_kit::WindowOptions {
            window_bounds: Some(gpui_kit::WindowBounds::Windowed(gpui_kit::Bounds { origin: Default::default(), size: gpui_kit::size(px(560.0), px(820.0)) })),
            ..Default::default()
        };
        let exports = Some(root.join(EXPORTS_DIR));
        let _ = gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| {
                let mut v = DocumentView::new(reader, Arc::new(opening), window, cx);
                v.set_exports_root(exports);
                v
            })
        })
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
