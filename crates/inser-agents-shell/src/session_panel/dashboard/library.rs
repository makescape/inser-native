//! US46 · T244 · La section « Bibliothèque » de la fiche d'une session : enregistrer la réponse
//! du dernier tour, rechercher, ouvrir l'historique d'un document, comparer, exporter et
//! restaurer sans écrasement. Toute E/S passe par une `LibrarySession` sur l'exécuteur de fond.
//!
//! Vue autonome : un `LibraryView` par session, gardé dans un registre global, pour ne pas
//! ajouter de champ à `SessionPanelView`. Aucun partage externe n'est proposé ici : la
//! bibliothèque est locale à ce poste (voir `docs/bibliotheque-projet.md`). Le partage invité
//! d'une version (US48) est une simulation locale, dans `guest` (voir `docs/partage-version.md`).

mod guest;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{AppContext as _, Global, PathPromptOptions};
use inser_agents::review::files::library::{
    LibrarySession, Notice, Offer, Resolution, SaveChoice, Target, Tone, access_label, comparison_lines, default_root, default_title,
    notice_for_error, notice_for_published, offer_label, origin_label as version_origin, version_caption,
};
use inser_agents::thread::rows::AssistantRow;
use inser_core::store::library::{
    Access, Conflict, DocumentId, DocumentSummary, Entry as LibraryEntry, Library, LibraryError, Published, Version, diff_pieces,
};

use super::*;

/// Au plus autant de vues gardées (les sessions récemment ouvertes).
const KEPT_VIEWS: usize = 8;
/// Résultats de recherche montrés.
const SHOWN_RESULTS: usize = 20;

#[derive(Default)]
struct Views(Vec<(String, Entity<LibraryView>)>);
impl Global for Views {}

#[cfg(test)]
struct TestRoot(PathBuf);
#[cfg(test)]
impl Global for TestRoot {}

fn library_root(cx: &App) -> Option<PathBuf> {
    #[cfg(test)]
    if cx.has_global::<TestRoot>() {
        return Some(cx.global::<TestRoot>().0.clone());
    }
    let _ = cx;
    default_root()
}

// Les identifiants de tâche ne sont uniques que dans le profil qui les a émis.
fn library_key(profile: &str, epoch: u64, project: &str, task: &str) -> String {
    inser_core::store::library::request_key(&[profile, &epoch.to_string(), project, task])
}

pub(super) fn library_view(profile: &str, epoch: u64, task_id: &str, project: &str, reply: Option<&AssistantRow>, cx: &mut App) -> Entity<LibraryView> {
    if !cx.has_global::<Views>() {
        cx.set_global(Views::default());
    }
    let key = library_key(profile, epoch, project, task_id);
    let existing = cx.global::<Views>().0.iter().find(|(id, _)| id == &key).map(|(_, v)| v.clone());
    let view = match existing {
        Some(v) => v,
        None => {
            let v = cx.new(|_| LibraryView::new(task_id, profile));
            let views = &mut cx.global_mut::<Views>().0;
            if views.len() >= KEPT_VIEWS {
                views.remove(0);
            }
            views.push((key, v.clone()));
            v
        }
    };
    let (project, reply) = (project.to_owned(), reply.cloned());
    view.update(cx, |v, cx| v.set_context(project, reply, cx));
    view
}

enum Opening {
    Idle,
    Pending,
    Ready(LibrarySession),
    Failed(String),
}

struct SaveForm {
    reply: AssistantRow,
    text: bool,
    images: Vec<bool>,
    title: Entity<InputState>,
    category: Entity<InputState>,
    access: Access,
    target: Target,
    _subscriptions: [Subscription; 2],
}

pub(crate) struct LibraryView {
    profile_dir: String,
    task_id: String,
    project: String,
    reply: Option<AssistantRow>,
    session: Opening,
    expanded: bool,
    documents: Vec<DocumentSummary>,
    results: Option<Vec<LibraryEntry>>,
    query: Option<(Entity<InputState>, Subscription)>,
    open: Option<(DocumentId, Vec<LibraryEntry>)>,
    form: Option<SaveForm>,
    conflict: Option<Box<Conflict>>,
    comparison: Option<(String, Vec<String>)>,
    notice: Option<Notice>,
    busy: bool,
    read_serial: u64,
    /// US48 : la fiche de partage invité d'une version de l'historique ouvert.
    share: Option<Entity<guest::ShareView>>,
    share_serial: u64,
    // Après un changement de version, seule la saisie non envoyée reste
    // accessible à son auteur. Elle n'appartient jamais au nouveau partage.
    retained: Option<Entity<guest::GuestReaderView>>,
}

impl LibraryView {
    fn new(task_id: &str, profile: &str) -> Self {
        Self {
            profile_dir: inser_core::store::library::fingerprint(profile.as_bytes()),
            task_id: task_id.to_owned(),
            project: String::new(),
            reply: None,
            session: Opening::Idle,
            expanded: false,
            documents: vec![],
            results: None,
            query: None,
            open: None,
            form: None,
            conflict: None,
            comparison: None,
            notice: None,
            busy: false,
            read_serial: 0,
            share: None,
            share_serial: 0,
            retained: None,
        }
    }

    fn set_context(&mut self, project: String, reply: Option<AssistantRow>, cx: &mut Context<Self>) {
        let moved = project != self.project;
        if moved {
            // Autre projet : rien de l'ancien n'est réaffiché avant relecture des droits.
            // US47 : le fil ne propose plus les documents de l'ancienne bibliothèque.
            let task_id = self.task_id.clone();
            inser_agents_ui::thread::timeline::document::ThreadDocuments::global(cx).update(cx, |d, cx| d.detach(&task_id, cx));
            self.project = project;
            self.session = Opening::Idle;
            self.documents.clear();
            self.results = None;
            self.open = None;
            self.form = None;
            self.conflict = None;
            self.comparison = None;
            self.notice = None;
            self.retire_share(cx);
            self.retained = None;
        }
        if moved || self.reply != reply {
            self.reply = reply;
            cx.notify();
        }
    }

    fn ensure_session(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.session, Opening::Idle | Opening::Failed(_)) || self.project.is_empty() {
            return;
        }
        let Some(root) = library_root(cx) else {
            self.session = Opening::Failed(tr("No data folder for the library.", "Aucun dossier de données pour la bibliothèque.").into());
            return;
        };
        self.session = Opening::Pending;
        let dir = root.join(&self.profile_dir);
        let project = self.project.clone();
        let task = cx.background_executor().spawn(async move {
            let lib = Arc::new(Library::open(&dir)?);
            let session = LibrarySession::open(lib, &project)?;
            let documents = session.documents()?;
            Ok::<_, LibraryError>((session, documents))
        });
        cx.spawn(async move |this, cx| {
            let opened = task.await;
            let _ = this.update(cx, |v, cx| {
                match opened {
                    Ok((session, documents)) => {
                        // US47 · T247 : la bibliothèque prête propose ses documents sous leurs messages.
                        let task_id = v.task_id.clone();
                        let shared = session.clone();
                        inser_agents_ui::thread::timeline::document::ThreadDocuments::global(cx).update(cx, |d, cx| d.attach(&task_id, shared, cx));
                        v.session = Opening::Ready(session);
                        v.documents = documents;
                    }
                    Err(e) => v.session = Opening::Failed(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn session(&self) -> Option<LibrarySession> {
        match &self.session {
            Opening::Ready(s) => Some(s.clone()),
            _ => None,
        }
    }

    /// Une écriture : une seule à la fois, son résultat toujours montré, puis tout est relu.
    fn write<T: Send + 'static>(
        &mut self,
        op: impl FnOnce(&LibrarySession) -> Result<T, LibraryError> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, LibraryError>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session().filter(|_| !self.busy) else { return };
        self.busy = true;
        self.notice = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move { op(&session) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |v, cx| {
                v.busy = false;
                done(v, result, cx);
                v.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Relit documents, recherche et historique ouvert ; une lecture plus ancienne est ignorée.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session() else { return };
        self.read_serial += 1;
        let serial = self.read_serial;
        let query = self.query.as_ref().map(|(q, _)| q.read(cx).value().to_string()).filter(|q| !q.trim().is_empty());
        let open = self.open.as_ref().map(|(d, _)| d.clone());
        let task = cx.background_executor().spawn(async move {
            let documents = session.documents();
            let results = query.map(|q| session.search(&q));
            let history = open.map(|d| (d.clone(), session.history(&d)));
            (documents, results, history)
        });
        cx.spawn(async move |this, cx| {
            let (documents, results, history) = task.await;
            let _ = this.update(cx, |v, cx| {
                if v.read_serial != serial {
                    return;
                }
                match documents {
                    Ok(d) => v.documents = d,
                    Err(e) => {
                        v.denied(e, cx);
                        cx.notify();
                        return;
                    }
                }
                v.results = match results {
                    Some(Ok(r)) => Some(r),
                    Some(Err(e)) => {
                        v.denied(e, cx);
                        cx.notify();
                        return;
                    }
                    None => None,
                };
                v.open = match history {
                    Some((d, Ok(h))) => Some((d, h)),
                    _ => None,
                };
                if let Some(share) = &v.share && !v.in_history(share.read(cx).version_id()) {
                    v.retire_share(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Un refus vide tout ce qui était affiché : rien de privé ne reste à l'écran.
    fn denied(&mut self, e: LibraryError, cx: &mut Context<Self>) {
        if matches!(e, LibraryError::Denied(_)) {
            self.documents.clear();
            self.results = None;
            self.open = None;
            self.comparison = None;
            self.retire_share(cx);
        }
        self.notice = Some(notice_for_error(&e));
    }

    fn in_history(&self, id: &inser_core::store::library::VersionId) -> bool {
        self.expanded && self.open.as_ref().is_some_and(|(_, entries)| {
            entries.iter().any(|e| e.complete && e.version.id == *id)
        })
    }

    fn retire_share(&mut self, cx: &mut Context<Self>) {
        self.share_serial += 1;
        if let Some(share) = self.share.take() {
            self.retained = share.update(cx, |s, cx| s.retire(cx));
        }
        if self.retained.as_ref().is_some_and(|r| !r.read(cx).has_draft(cx)) {
            self.retained = None;
        }
    }

    /// US48 : ouvre (ou referme) la fiche de partage invité de `version`. Les valeurs privées
    /// de cette session (dossier, tâche, profil, projet) sont expurgées de l'aperçu.
    fn open_share(&mut self, version: Version, cx: &mut Context<Self>) {
        if !self.in_history(&version.id) { return; }
        let close = self.share.as_ref().is_some_and(|s| s.read(cx).version_id() == &version.id);
        self.retire_share(cx);
        cx.notify();
        if close || self.retained.is_some() { return; }
        let serial = self.share_serial;
        let Some(session) = self.session() else { return };
        let private = vec![self.project.clone(), self.task_id.clone(), session.who().to_string(), session.project().to_string()];
        let opened_at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0).to_string();
        let nonce = inser_core::store::library::request_key(&[&self.task_id, version.id.as_str(), &opened_at]);
        let root = session.library().root().join(inser_core::store::guest::GUEST_DIR);
        let task = cx.background_executor().spawn(async move { inser_core::store::guest::ShareStore::at(&root) });
        cx.spawn(async move |this, cx| {
            let opened = task.await;
            let _ = this.update(cx, |v, cx| {
                if serial != v.share_serial || !v.in_history(&version.id) { return; }
                match opened {
                    Ok(store) => {
                        let view = cx.new(|_| guest::ShareView::new(session, Arc::new(store), version, private, nonce));
                        view.update(cx, |s, cx| s.refresh(cx));
                        v.share = Some(view);
                    }
                    Err(e) => v.notice = Some(Notice { text: e.to_string(), tone: Tone::Danger, offers: vec![] }),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reply) = &self.reply else { return };
        let title = default_title(reply);
        let field = |placeholder: &'static str, value: String, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut s = InputState::new(window, cx).placeholder(placeholder);
                s.set_value(value, window, cx);
                s
            })
        };
        let title = field(tr("Name", "Nom"), title, window, cx);
        let category = field(tr("Category (optional)", "Catégorie (facultative)"), String::new(), window, cx);
        let on_enter = |this: &mut Self, _: &Entity<InputState>, e: &InputEvent, _: &mut Window, cx: &mut Context<Self>| {
            if let InputEvent::PressEnter { .. } = e {
                this.save(cx);
            }
        };
        let subscriptions = [cx.subscribe_in(&title, window, on_enter), cx.subscribe_in(&category, window, on_enter)];
        title.update(cx, |s, cx| s.focus(window, cx));
        // Une nouvelle version de l'historique ouvert, sinon un nouveau document.
        let target = match &self.open {
            Some((doc, history)) => match history.iter().map(|e| &e.version).max_by_key(|v| v.number) {
                Some(head) => Target::NewVersion { document: doc.clone(), parent: head.id.clone() },
                None => Target::NewDocument,
            },
            None => Target::NewDocument,
        };
        self.form = Some(SaveForm {
            reply: reply.clone(),
            text: !reply.text.trim().is_empty(),
            images: vec![true; reply.shown.len()],
            title, category, access: Access::Private, target, _subscriptions: subscriptions });
        self.conflict = None;
        self.notice = None;
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        let mut reply = form.reply.clone();
        if !form.text { reply.text.clear(); }
        reply.shown = reply.shown.into_iter().zip(&form.images).filter_map(|(img, keep)| keep.then_some(img)).collect();
        if reply.text.trim().is_empty() && reply.shown.is_empty() { return; }
        let choice = SaveChoice {
            title: form.title.read(cx).value().to_string(),
            category: form.category.read(cx).value().to_string(),
            access: form.access,
            target: form.target.clone(),
        };
        let task_id = self.task_id.clone();
        self.write(
            move |s| s.save_reply(&task_id, &reply, &choice),
            |v, result, cx| v.published(result, true, cx),
            cx,
        );
    }

    fn published(&mut self, result: Result<Published, LibraryError>, close_form: bool, cx: &mut Context<Self>) {
        match result {
            Ok(p) => {
                self.retire_share(cx);
                self.notice = Some(notice_for_published(&p));
                self.conflict = None;
                self.comparison = None;
                self.open = Some((p.version.document.clone(), vec![]));
                if close_form {
                    self.form = None;
                }
            }
            Err(LibraryError::Conflict(c)) => {
                self.notice = Some(notice_for_error(&LibraryError::Conflict(c.clone())));
                self.conflict = Some(c);
            }
            Err(e) => self.denied(e, cx),
        }
    }

    fn resolve(&mut self, offer: Offer, cx: &mut Context<Self>) {
        let Some(conflict) = self.conflict.clone() else { return };
        match offer {
            Offer::Compare => {
                let lines = match &conflict.head {
                    Some(head) => {
                        let mut lines = vec![tr_format!("v{} ↔ your version", "v{} ↔ ta version", head.number)];
                        lines.extend(
                            diff_pieces(&head.pieces, &conflict.staged)
                                .iter()
                                .map(|d| format!("{} · {}", d.name, inser_agents::review::files::library::change_label(d.change))),
                        );
                        lines
                    }
                    None => vec![],
                };
                self.comparison = Some((tr("Conflict", "Collision").to_owned(), lines));
                cx.notify();
            }
            Offer::SaveOnHead | Offer::SaveVariant => {
                let resolution = if offer == Offer::SaveOnHead { Resolution::OnHead } else { Resolution::Variant };
                self.write(move |s| s.resolve(&conflict, resolution), |v, r, cx| v.published(r, true, cx), cx);
            }
        }
    }

    fn restore(&mut self, version: Version, cx: &mut Context<Self>) {
        // La base est la dernière version affichée : si elle a changé entre-temps, collision.
        let Some(head) = self.open.as_ref().and_then(|(_, h)| h.iter().map(|e| e.version.id.clone()).next_back()) else { return };
        self.write(move |s| s.restore(&version, &head), |v, r, cx| v.published(r, false, cx), cx);
    }

    fn compare_previous(&mut self, version: Version, cx: &mut Context<Self>) {
        let Some(previous) = self
            .open
            .as_ref()
            .and_then(|(_, h)| h.iter().filter(|e| e.version.number < version.number).map(|e| e.version.id.clone()).next_back())
        else {
            return;
        };
        self.write(
            move |s| s.compare(&previous, &version.id),
            |v, r, cx| match r {
                Ok(c) => v.comparison = Some((format!("v{} ↔ v{}", c.left.number, c.right.number), comparison_lines(&c))),
                Err(e) => v.denied(e, cx),
            },
            cx,
        );
    }

    fn export(&mut self, version: Version, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("Export here", "Exporter ici").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(into) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |v, cx| {
                v.write(move |s| s.export(&version.id, &into), |v, r: Result<PathBuf, LibraryError>, cx| match r {
                    Ok(dir) => v.notice = Some(exported_notice(&dir)),
                    Err(e) => v.denied(e, cx),
                }, cx);
            });
        })
        .detach();
    }

    fn select(&mut self, document: DocumentId, cx: &mut Context<Self>) {
        self.retire_share(cx);
        self.open = Some((document, vec![]));
        cx.notify();
        self.comparison = None;
        self.refresh(cx);
    }

    fn ensure_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.query.is_some() {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search the library", "Rechercher dans la bibliothèque")));
        let sub = cx.subscribe_in(&input, window, |this, _, e: &InputEvent, _, cx| {
            if let InputEvent::Change = e {
                this.refresh(cx);
            }
        });
        self.query = Some((input, sub));
    }
}

fn exported_notice(dir: &Path) -> Notice {
    let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
    Notice { text: tr_format!("Exported to {name}.", "Exportée dans {name}."), tone: Tone::Success, offers: vec![] }
}

fn tone_color(tone: Tone, cx: &App) -> gpui_kit::Rgba {
    let t = cx.tokens();
    match tone {
        Tone::Success | Tone::Info => t.fg_soft,
        Tone::Warning => t.diag_warning,
        Tone::Danger => t.diag_error,
    }
}

fn field(id: &'static str, label: &'static str, input: &Entity<InputState>, _window: &Window, cx: &App) -> AnyElement {
    let t = cx.tokens();
    div()
        .id(id)
        .mx(px(6.0))
        .my(px(2.0))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(div().text_role(typography::CAPTION, cx).text_color(t.fg_muted).child(label))
        .child(
            div()
                .h(px(28.0))
                .flex()
                .items_center()
                .rounded(px(6.0))
                .bg(t.fills().field)
                .px(px(8.0))
                .border_1()
                .border_color(t.hairline)
                .child(div().flex_1().min_w_0().child(inser_ui::field::bare_input(input, typography::INPUT, cx).small())),
        )
        .into_any_element()
}

fn button(id: impl Into<SharedString>, label: impl Into<SharedString>, enabled: bool, on_click: RowClick, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let label: SharedString = label.into();
    div()
        .id(id.into())
        .role(gpui_kit::Role::Button)
        .aria_label(label.clone())
        .test_support()
        .flex_none()
        .px(px(8.0))
        .py(px(3.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(t.hairline)
        .text_role(typography::BUTTON_SM, cx)
        .text_color(if enabled { t.fg_soft } else { t.fg_faint })
        .child(label)
        .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover)).on_click(move |_, w, cx| on_click(w, cx)))
        .into_any_element()
}

impl Render for LibraryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.weak_entity();
        let on = |f: fn(&mut LibraryView, &mut Window, &mut Context<LibraryView>)| -> RowClick {
            let me = me.clone();
            Box::new(move |w, cx| {
                let _ = me.update(cx, |v, cx| f(v, w, cx));
            })
        };
        let mut children: Vec<AnyElement> = vec![];
        let ready = matches!(self.session, Opening::Ready(_));
        let can_save = self.reply.is_some() && !self.busy && self.form.is_none();

        // Enregistrer ouvre la bibliothèque au besoin.
        let save_click: RowClick = {
            let me = me.clone();
            Box::new(move |w, cx| {
                let _ = me.update(cx, |v, cx| {
                    v.ensure_session(cx);
                    v.open_form(w, cx);
                });
            })
        };
        children.push(row(
            "agents-sp-library-save",
            Lucide::Plus,
            tr("Save to library…", "Enregistrer dans la bibliothèque…"),
            None,
            Some(if self.reply.is_some() {
                tr("Keep this reply and its images as a version", "Conserver cette réponse et ses images comme une version").into()
            } else {
                tr("No finished reply to save yet", "Aucune réponse terminée à enregistrer").into()
            }),
            can_save.then_some(save_click),
            cx,
        ));
        let count = self.documents.len();
        let browse_label = if ready && count > 0 {
            tr_format!("Browse library ({count})", "Parcourir la bibliothèque ({count})")
        } else {
            tr("Browse library", "Parcourir la bibliothèque").to_owned()
        };
        children.push(row(
            "agents-sp-library-browse",
            Lucide::Layers,
            browse_label,
            Some(muted(if self.expanded { tr("Hide", "Masquer") } else { tr("Show", "Afficher") }, cx)),
            None,
            Some(on(|v, _, cx| {
                v.expanded = !v.expanded;
                if !v.expanded { v.retire_share(cx); }
                v.ensure_session(cx);
                v.refresh(cx);
                cx.notify();
            })),
            cx,
        ));

        match &self.session {
            Opening::Failed(e) => children.push(note(e.clone(), cx.tokens().diag_error, cx)),
            Opening::Pending if self.expanded || self.form.is_some() => children.push(note(tr("Opening the library…", "Ouverture de la bibliothèque…"), cx.tokens().fg_muted, cx)),
            _ => {}
        }

        if let Some(form) = &self.form {
            children.push(field("agents-sp-library-name", tr("Name", "Nom"), &form.title, window, cx));
            children.push(field("agents-sp-library-category", tr("Category", "Catégorie"), &form.category, window, cx));
            if !form.reply.shown.is_empty() {
                let mut pieces = Vec::new();
                if !form.reply.text.trim().is_empty() {
                    pieces.push((None, form.text, tr("Reply text", "Texte de la réponse").to_string()));
                }
                for (i, image) in form.reply.shown.iter().enumerate() {
                    let n = i + 1;
                    let name = image.label.clone().unwrap_or_else(|| format!("Image {n}"));
                    pieces.push((Some(i), form.images[i], name));
                }
                for (index, selected, title) in pieces {
                    let view = me.clone();
                    let prefix = if selected { tr("Included", "Inclus") } else { tr("Excluded", "Exclu") };
                    children.push(button(
                        format!("agents-sp-library-piece-{index:?}"),
                        format!("{prefix} · {title}"),
                        !self.busy,
                        Box::new(move |_, cx| {
                            let _ = view.update(cx, |v, cx| {
                            if let Some(f) = &mut v.form {
                                match index {
                                    None => f.text = !f.text,
                                    Some(i) => if let Some(flag) = f.images.get_mut(i) { *flag = !*flag; },
                                }
                                cx.notify();
                            }
                            });
                        }), cx));
                }
            }
            let has_content = form.text || form.images.iter().any(|keep| *keep);
            let (access_icon, access_hint) = match form.access {
                Access::Private => (Lucide::Lock, tr("Only you can read it. Click to share with project members.", "Toi seul peux la lire. Clique pour la rendre lisible aux membres du projet.")),
                Access::Project => (Lucide::Files, tr("Readable by this project’s members on this library. Click to make it private.", "Lisible par les membres du projet sur cette bibliothèque. Clique pour la rendre privée.")),
            };
            children.push(row(
                "agents-sp-library-access",
                access_icon,
                tr_format!("Access: {}", "Accès : {}", access_label(form.access)),
                None,
                Some(access_hint.into()),
                Some(on(|v, _, cx| {
                    if let Some(f) = &mut v.form {
                        f.access = if f.access == Access::Private { Access::Project } else { Access::Private };
                        cx.notify();
                    }
                })),
                cx,
            ));
            let target = match &form.target {
                Target::NewDocument => tr("Saves as a new document", "Enregistre un nouveau document").to_owned(),
                Target::NewVersion { .. } => {
                    let title = self.open.as_ref().and_then(|(_, h)| h.last()).map(|e| e.version.title.clone()).unwrap_or_default();
                    tr_format!("Saves a new version of {title}", "Enregistre une nouvelle version de {title}")
                }
            };
            children.push(note(target, cx.tokens().fg_muted, cx));
            children.push(
                div()
                    .flex()
                    .gap(px(6.0))
                    .mx(px(6.0))
                    .my(px(4.0))
                    .child(button("agents-sp-library-confirm", tr("Save", "Enregistrer"), ready && !self.busy && has_content, on(|v, _, cx| v.save(cx)), cx))
                    .child(button(
                        "agents-sp-library-cancel",
                        tr("Cancel", "Annuler"),
                        !self.busy,
                        on(|v, _, cx| {
                            v.form = None;
                            cx.notify();
                        }),
                        cx,
                    ))
                    .into_any_element(),
            );
        }

        if self.busy {
            children.push(note(tr("Working…", "En cours…"), cx.tokens().fg_muted, cx));
        }
        if let Some(notice) = &self.notice {
            let color = tone_color(notice.tone, cx);
            children.push(
                div()
                    .id("agents-sp-library-notice")
                    .role(gpui_kit::Role::Label)
                    .aria_label(SharedString::from(notice.text.clone()))
                    .child(note(notice.text.clone(), color, cx))
                    .into_any_element(),
            );
            if !notice.offers.is_empty() {
                let offers = notice.offers.iter().map(|&offer| {
                    let me = me.clone();
                    let click: RowClick = Box::new(move |_, cx| {
                        let _ = me.update(cx, |v, cx| v.resolve(offer, cx));
                    });
                    button(SharedString::from(format!("agents-sp-library-offer-{offer:?}")), offer_label(offer), !self.busy, click, cx)
                });
                children.push(div().flex().flex_wrap().gap(px(6.0)).mx(px(6.0)).my(px(2.0)).children(offers).into_any_element());
            }
        }
        if let Some((title, lines)) = &self.comparison {
            let t = *cx.tokens();
            children.push(
                div()
                    .id("agents-sp-library-compare")
                    .role(gpui_kit::Role::Label)
                    .aria_label(SharedString::from(format!("{title}. {}", lines.join(". "))))
                    .mx(px(6.0))
                    .my(px(2.0))
                    .p(px(6.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(t.hairline)
                    .text_role(typography::CAPTION, cx)
                    .text_color(t.fg_soft)
                    .child(div().text_color(t.fg_muted).child(title.clone()))
                    .children(lines.iter().map(|l| div().child(l.clone())))
                    .into_any_element(),
            );
        }

        if self.expanded && ready {
            self.ensure_query(window, cx);
            if let Some((query, _)) = &self.query {
                children.push(field("agents-sp-library-search", tr("Search", "Rechercher"), query, window, cx));
            }
            let me_profile = self.session().map(|s| s.who().clone());
            let listed: Vec<(DocumentId, Version)> = match &self.results {
                Some(results) => results.iter().take(SHOWN_RESULTS).map(|e| (e.version.document.clone(), e.version.clone())).collect(),
                None => self.documents.iter().take(SHOWN_RESULTS).map(|d| (d.document.clone(), d.latest.clone())).collect(),
            };
            if listed.is_empty() {
                let empty = if self.results.is_some() { tr("No readable result.", "Aucun résultat lisible.") } else { tr("Nothing saved yet.", "Rien d’enregistré pour l’instant.") };
                children.push(note(empty, cx.tokens().fg_muted, cx));
            }
            for (i, (doc, version)) in listed.into_iter().enumerate() {
                let me = me.clone();
                let target = doc.clone();
                let click: RowClick = Box::new(move |_, cx| {
                    let target = target.clone();
                    let _ = me.update(cx, |v, cx| v.select(target, cx));
                });
                let caption = me_profile.as_ref().map(|p| version_caption(&version, p)).unwrap_or_default();
                children.push(row(
                    format!("agents-sp-library-item-{i}"),
                    if version.access == Access::Private { Lucide::Lock } else { Lucide::Files },
                    version.title.clone(),
                    Some(muted(format!("v{}", version.number), cx)),
                    Some(caption.into()),
                    Some(click),
                    cx,
                ));
            }
            if let (Some((_, history)), Some(profile)) = (&self.open, &me_profile) {
                for entry in history.iter().rev() {
                    children.push(self.version_row(entry, profile, &me, cx));
                }
            }
            if let Some(retained) = &self.retained {
                children.push(retained.clone().into_any_element());
            }
            if let Some(share) = &self.share {
                children.push(share.clone().into_any_element());
            }
        }
        section(tr("Library", "Bibliothèque"), children, cx)
    }
}

/// Ce qu'une action de ligne de version fait sur la vue.
type VersionAction = Box<dyn Fn(&mut LibraryView, Version, &mut Window, &mut Context<LibraryView>)>;

impl LibraryView {
    fn version_row(&self, entry: &LibraryEntry, me: &inser_core::store::library::ProfileId, view: &gpui_kit::WeakEntity<Self>, cx: &App) -> AnyElement {
        let v = &entry.version;
        let t = *cx.tokens();
        let n = v.number;
        let caption = version_caption(v, me);
        let origin = version_origin(&v.origin);
        let action = |kind: &'static str, lucide: Lucide, label: String, f: VersionAction| {
            let (view, version) = (view.clone(), v.clone());
            small(
                format!("agents-sp-library-{kind}-{n}").into(),
                lucide,
                14.,
                label.into(),
                move |w, cx| {
                    let version = version.clone();
                    let _ = view.update(cx, |this, cx| f(this, version, w, cx));
                },
                cx,
            )
        };
        let enabled = entry.complete && !self.busy;
        let mut actions = vec![];
        if enabled {
            if n > 1 {
                actions.push(action("compare", Lucide::GitCompare, tr_format!("Compare v{n} with the previous version", "Comparer la v{n} à la précédente"), Box::new(|this, v, _, cx| this.compare_previous(v, cx))));
            }
            actions.push(action("restore", Lucide::RotateCcw, tr_format!("Restore v{n} as a new version", "Restaurer la v{n} en nouvelle version"), Box::new(|this, v, _, cx| this.restore(v, cx))));
            actions.push(action("export", Lucide::Download, tr_format!("Export v{n} to a folder…", "Exporter la v{n} dans un dossier…"), Box::new(|this, v, w, cx| this.export(v, w, cx))));
            actions.push(action("share", Lucide::Link2, tr_format!("Share v{n} with a guest (local simulation)…", "Partager la v{n} avec un invité (simulation locale)…"), Box::new(|this, v, _, cx| this.open_share(v, cx))));
        }
        let status = if entry.complete { origin } else { tr("Incomplete on this device", "Incomplète sur ce poste").to_owned() };
        div()
            .id(SharedString::from(format!("agents-sp-library-version-{n}")))
            .role(gpui_kit::Role::Label)
            .aria_label(SharedString::from(format!("{caption} · {status}")))
            .flex()
            .items_center()
            .gap(px(4.0))
            .mx(px(6.0))
            .pl(px(18.0))
            .min_h(px(26.0))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(div().truncate().text_role(typography::CAPTION, cx).text_color(t.fg_soft).child(caption))
                    .child(div().truncate().text_role(typography::CAPTION, cx).text_color(if entry.complete { t.fg_muted } else { t.diag_warning }).child(status)),
            )
            .children(actions)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::review::files::library::Offer;
    use inser_core::i18n::{Language, with_language};

    #[test]
    fn library_export_notice_names_only_the_new_folder() {
        let n = with_language(Language::French, || exported_notice(Path::new("/tmp/jetable/Rapport-v1")));
        assert_eq!(n.text, "Exportée dans Rapport-v1.");
        let n = with_language(Language::English, || exported_notice(Path::new("/tmp/jetable/Rapport-v1")));
        assert_eq!(n.text, "Exported to Rapport-v1.");
        assert_eq!(with_language(Language::French, || offer_label(Offer::SaveOnHead)), "Enregistrer sur la dernière");
    }

    #[gpui_kit::test]
    fn flo_a01_bibliotheque_jetable_depuis_la_fiche_flottante(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let app = crate::view::panel_tests::Fixture::titled(cx, 720., 480.);
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| cx.set_global(TestRoot(dir.path().join("library"))));
        let click = |cx: &mut gpui_kit::TestAppContext, id: &'static str| {
            cx.update_window(app.window, |_, w, cx| w.click(id, cx)).unwrap();
            app.settle(cx);
        };
        cx.update(|cx| show_section(Section::Library, cx));
        click(cx, "agents-tb-session-panel");
        click(cx, "agents-sp-library-browse");
        let view = cx.read(|cx| cx.global::<Views>().0.last().unwrap().1.clone());
        assert!(view.read_with(cx, |v, _| v.expanded && v.session().is_some() && v.query.is_some()));
        click(cx, "agents-tb-session-panel");
        click(cx, "agents-tb-session-panel");
        assert!(view.read_with(cx, |v, cx| v.expanded && cx.global::<Views>().0.len() == 1));
        click(cx, "agents-sp-library-browse");
        assert!(!view.read_with(cx, |v, _| v.expanded));
        assert!(app.mock.calls_to("harness_send").is_empty());
    }

    /// Fixture rendue : une bibliothèque jetable, le double d'une réponse du fil, deux
    /// enregistrements, une recherche et une restauration, rendus en anglais puis en français.
    #[gpui_kit::test]
    fn library_view_renders_saves_searches_and_restores(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::persist::{Storage, set_storage};

        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            inser_agents_ui::init(cx);
            cx.set_global(TestRoot(dir.path().join("library")));
        });
        let v1 = library_key("fixture", 1, "/projet", "t1");
        assert_ne!(v1, library_key("fixture-2", 1, "/projet", "t1"));
        assert_ne!(v1, library_key("fixture", 2, "/projet", "t1"));
        assert_ne!(v1, library_key("fixture", 1, "/autre", "t1"));
        let reply = |id: &str, text: &str| AssistantRow { id: id.into(), ts: 2, text: text.into(), progress: false, shown: vec![] };
        let (window, view) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| LibraryView::new("t-fictive", "fixture"))).unwrap());
        let render = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
            cx.run_until_parked();
        };
        view.update(cx, |v, cx| v.set_context("/fictif/projet-bibliotheque".into(), Some(reply("m1", "# Rapport\nPremière version")), cx));
        render(cx);
        let notice = |cx: &mut gpui_kit::TestAppContext| view.read_with(cx, |v, _| v.notice.as_ref().map(|n| n.text.clone()));

        // Enregistrer : formulaire, nom prérempli, privé par défaut.
        cx.update_window(window, |_, w, cx| view.update(cx, |v, cx| {
            v.ensure_session(cx);
            v.open_form(w, cx);
        }))
        .unwrap();
        cx.run_until_parked();
        let (title, access) = view.read_with(cx, |v, cx| {
            let f = v.form.as_ref().unwrap();
            (f.title.read(cx).value().to_string(), f.access)
        });
        assert_eq!((title.as_str(), access), ("Rapport", Access::Private));
        // Une autre réponse est arrivée pendant la saisie du nom.
        view.update(cx, |v, cx| {
            v.set_context("/fictif/projet-bibliotheque".into(), Some(reply("nouveau", "Autre réponse")), cx);
            v.save(cx);
        });
        cx.run_until_parked();
        assert_eq!(notice(cx).as_deref(), Some("Saved as version 1."));
        let (session, version) = view.read_with(cx, |v, _| (v.session().unwrap(), v.documents[0].latest.clone()));
        let body = session.read_text(&version.id, &version.pieces[0].name).unwrap();
        assert!(body.contains("Première version"), "{body}");
        render(cx);

        // Deuxième version du document ouvert.
        view.update(cx, |v, cx| v.set_context("/fictif/projet-bibliotheque".into(), Some(reply("m2", "# Rapport\nDeuxième version")), cx));
        cx.update_window(window, |_, w, cx| view.update(cx, |v, cx| v.open_form(w, cx))).unwrap();
        assert!(view.read_with(cx, |v, _| matches!(v.form.as_ref().unwrap().target, Target::NewVersion { .. })));
        view.update(cx, |v, cx| v.save(cx));
        cx.run_until_parked();
        assert_eq!(notice(cx).as_deref(), Some("Saved as version 2."));

        // Recherche puis restauration de la v1 : une troisième version, les deux premières intactes.
        view.update(cx, |v, cx| {
            v.expanded = true;
            cx.notify();
        });
        render(cx);
        let query = view.read_with(cx, |v, _| v.query.as_ref().map(|(q, _)| q.clone())).unwrap();
        cx.update_window(window, |_, w, cx| query.update(cx, |q, cx| q.set_value("v1", w, cx))).unwrap();
        view.update(cx, |v, cx| v.refresh(cx));
        cx.run_until_parked();
        let found = view.read_with(cx, |v, _| v.results.clone().unwrap());
        assert_eq!(found.iter().map(|e| e.version.number).collect::<Vec<_>>(), [1]);
        let v1 = found[0].version.clone();
        view.update(cx, |v, cx| v.select(v1.document.clone(), cx));
        cx.run_until_parked();
        view.update(cx, |v, cx| v.restore(v1.clone(), cx));
        cx.run_until_parked();
        assert_eq!(notice(cx).as_deref(), Some("Version 1 restored as version 3."));
        let history = view.read_with(cx, |v, _| v.open.clone().unwrap().1);
        assert_eq!(history.iter().map(|e| e.version.number).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(history[2].version.pieces, history[0].version.pieces);
        render(cx);

        // Comparaison avec la précédente, puis rendu en français.
        view.update(cx, |v, cx| v.compare_previous(history[1].version.clone(), cx));
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |v, _| v.comparison.clone().unwrap().0), "v1 ↔ v2");
        with_language(Language::French, || render(cx));
        // US48 : la fiche de version ouvre le partage invité de cette version, puis le referme.
        view.update(cx, |v, cx| v.open_share(history[1].version.clone(), cx));
        cx.run_until_parked();
        let shared = view.read_with(cx, |v, cx| v.share.as_ref().map(|s| s.read(cx).version_id().clone()));
        assert_eq!(shared.as_ref(), Some(&history[1].version.id));
        render(cx);
        view.update(cx, |v, cx| v.open_share(history[1].version.clone(), cx));
        assert!(view.read_with(cx, |v, _| v.share.is_none()));
        assert_eq!(with_language(Language::French, || notice_for_published(&Published { version: history[2].version.clone(), deduplicated: true, index_current: true }).text), "Déjà enregistrée comme version 3. Rien n’a été ajouté.");
        // Aucune écriture hors de la bibliothèque jetable.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
