//! US48 · T253 · Partager une version de la bibliothèque avec un invité, depuis la fiche de
//! version : aperçu exact de la projection expurgée, choix des pièces, du droit et de la durée,
//! remise du lien pour copie volontaire, suivi des retours et révocation immédiate.
//!
//! Aucun service de partage n'existe : les liens sont des liens de simulation, ouverts par le
//! [`GuestReaderView`] de ce poste. Ce lecteur ne reçoit que le dossier des partages et le lien :
//! ni session de bibliothèque, ni projet, ni fil, ni outil. Rien n'est écrit dans le
//! presse-papiers : l'utilisateur sélectionne et copie lui-même le lien affiché sur demande.
//! Toute E/S passe par l'exécuteur de fond.

mod pages;
use pages::Page;

use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use inser_agents::review::files::library::{LibrarySession, Tone, date_label};
use inser_core::harness::guest::{DURATIONS_MS, Endpoint, GuestLink, Refusal, Right, State};
use inser_core::store::guest::{Comment, CommentDraft, Grant, GuestPage, Posted, Preview, ShareError, ShareStore, ShareSummary, Zone};
use inser_core::store::library::{Version, request_key};

use super::*;

// Les fenêtres du même profil partagent les notifications, sans contenu
// de commentaire ni secret. Chaque fiche relit ses propres droits.
struct Signals;
struct LocalSignals(Entity<Signals>);
impl Global for LocalSignals {}
enum Update { Comment(String), Revoked(String) }
struct Change(Arc<ShareStore>, Update);
impl gpui_kit::EventEmitter<Change> for Signals {}

fn signals(cx: &mut App) -> Entity<Signals> {
    if !cx.has_global::<LocalSignals>() {
        let entity = cx.new(|_| Signals);
        cx.set_global(LocalSignals(entity));
    }
    cx.global::<LocalSignals>().0.clone()
}

fn texty(name: &str, media: &str) -> bool {
    let name = name.to_lowercase();
    media.starts_with("text/") || media == "application/json" || [".md", ".txt", ".json"].iter().any(|e| name.ends_with(e))
}

fn duration_label(i: usize) -> &'static str {
    match i {
        0 => tr("1 hour", "1 heure"),
        1 => tr("1 day", "1 jour"),
        2 => tr("7 days", "7 jours"),
        _ => tr("30 days", "30 jours"),
    }
}

fn right_code(r: Right) -> &'static str {
    match r {
        Right::Read => "read",
        Right::Comment => "comment",
    }
}

fn notice_el(id: &'static str, notice: &Option<(String, Tone)>, cx: &App) -> Option<AnyElement> {
    let (text, tone) = notice.as_ref()?;
    Some(
        div()
            .id(id)
            .role(gpui_kit::Role::Label)
            .aria_label(SharedString::from(text.clone()))
            .child(note(text.clone(), tone_color(*tone, cx), cx))
            .into_any_element(),
    )
}

fn frame(id: &'static str, children: Vec<AnyElement>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    div()
        .id(id)
        .flex()
        .flex_col()
        .flex_none()
        .min_w_0()
        .mx(px(6.0))
        .my(px(4.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(t.hairline)
        .children(children)
        .into_any_element()
}

fn comment_line(c_author: &str, piece: &str, body: &str) -> String {
    format!("{c_author} · {piece} — {body}")
}

// ---------- fiche de partage (propriétaire) ----------

pub(crate) struct ShareView {
    session: LibrarySession,
    store: Arc<ShareStore>,
    version: Version,
    /// Valeurs à expurger : dossier du projet, session, profil, projet.
    private: Vec<String>,
    nonce: String,
    /// Nom, retenue, texte.
    include: Vec<(String, bool, bool)>,
    preview: Option<Arc<Preview>>,
    pages: Vec<Option<Page>>,
    read_serial: u64,
    updates: Option<Subscription>,
    retired: bool,
    right: Right,
    duration: usize,
    /// Le lien remis à la création (libellé de l'invité, lien) ; gardé en mémoire seulement.
    created: Option<(String, GuestLink)>,
    shown_link: Option<Entity<InputState>>,
    shares: Vec<ShareSummary>,
    comments: Vec<Comment>,
    notice: Option<(String, Tone)>,
    busy: bool,
    reader: Option<Entity<GuestReaderView>>,
}

impl ShareView {
    pub(super) fn new(session: LibrarySession, store: Arc<ShareStore>, version: Version, private: Vec<String>, nonce: String) -> Self {
        // Les textes sont retenus d'office ; une image n'est pas expurgée et reste à cocher.
        let include = version.pieces.iter().map(|p| (p.name.clone(), texty(&p.name, &p.media), texty(&p.name, &p.media))).collect();
        Self {
            session,
            store,
            version,
            private,
            nonce,
            include,
            preview: None,
            pages: vec![],
            read_serial: 0,
            updates: None,
            retired: false,
            right: Right::Read,
            duration: 1,
            created: None,
            shown_link: None,
            shares: vec![],
            comments: vec![],
            notice: None,
            busy: false,
            reader: None,
        }
    }

    pub(super) fn version_id(&self) -> &inser_core::store::library::VersionId {
        &self.version.id
    }

    /// Une opération : une seule à la fois, son résultat toujours montré, puis tout est relu.
    fn run<T: Send + 'static>(
        &mut self,
        on_success: Option<Update>,
        op: impl FnOnce(&LibrarySession, &ShareStore) -> Result<T, ShareError> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, ShareError>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.retired { return; }
        self.busy = true;
        self.notice = None;
        cx.notify();
        self.read_serial += 1;
        let (session, store) = (self.session.clone(), self.store.clone());
        let change = on_success.map(|event| (signals(cx), Change(store.clone(), event)));
        let task = cx.background_executor().spawn(async move { op(&session, &store) });
        cx.spawn(async move |this, cx| {
            let out = task.await;
            // Une révocation publiée reste valable même si son auteur a
            // changé de version ou fermé sa fiche pendant l'écriture.
            if out.is_ok() && let Some((bus, event)) = change {
                bus.update(cx, |_, cx| cx.emit(event));
            }
            let _ = this.update(cx, |v, cx| {
                if v.retired { return; }
                v.busy = false;
                done(v, out, cx);
                v.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Relit les partages et les retours de cette version, droits compris.
    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.updates.is_none() {
            let updates = signals(cx);
            self.updates = Some(cx.subscribe(&updates, |this, _, Change(store, event), cx| {
                if this.store.root() != store.root() { return; }
                let id = match event {
                    Update::Revoked(id) => {
                        this.revoke_view(id, Refusal::Revoked, cx);
                        id
                    }
                    Update::Comment(id) => id,
                };
                if this.shares.iter().any(|s| s.id == *id)
                    || this.created.as_ref().is_some_and(|(_, l)| l.share() == id)
                {
                    this.refresh(cx);
                }
            }));
        }
        let (session, store, version) = (self.session.clone(), self.store.clone(), self.version.id.clone());
        self.read_serial += 1;
        let serial = self.read_serial;
        let task = cx.background_executor().spawn(async move {
            let lib = session.library().clone();
            let shares = store.shares(&*lib, session.who(), session.project(), Some(&version));
            let comments = store.comments(&*lib, session.who(), session.project(), &version);
            (shares, comments)
        });
        cx.spawn(async move |this, cx| {
            let (shares, comments) = task.await;
            let _ = this.update(cx, |v, cx| {
                if serial != v.read_serial { return; }
                match (shares, comments) {
                    (Ok(s), Ok(c)) => {
                        for share in &s {
                            if share.state != State::Active {
                                v.revoke_view(&share.id, if share.state == State::Expired { Refusal::Expired } else { Refusal::Revoked }, cx);
                            }
                        }
                        v.shares = s;
                        v.comments = c;
                    }
                    (Err(e), _) | (_, Err(e)) => {
                        // Un refus vide tout : rien de privé ne reste à l'écran.
                        v.shares.clear();
                        v.comments.clear();
                        v.reset_projection(cx);
                        v.notice = Some((e.to_string(), Tone::Danger));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn revoke_view(&mut self, share: &str, reason: Refusal, cx: &mut Context<Self>) {
        if self.created.as_ref().is_some_and(|(_, l)| l.share() == share) {
            self.created = None;
            self.shown_link = None;
            self.preview = None;
            self.pages.clear();
        }
        if let Some(reader) = &self.reader
            && reader.read(cx).link.as_ref().is_some_and(|l| l.share() == share)
        {
            reader.update(cx, |r, cx| r.refused(reason, cx));
        }
        cx.notify();
    }

    fn retire_reader(&mut self, cx: &mut Context<Self>) {
        if let Some(reader) = &self.reader
            && !reader.update(cx, |r, cx| r.retire(cx))
        {
            self.reader = None;
        }
    }

    fn reset_projection(&mut self, cx: &mut Context<Self>) {
        self.preview = None;
        self.pages.clear();
        self.created = None;
        self.shown_link = None;
        self.notice = None;
        self.retire_reader(cx);
        cx.notify();
    }

    pub(super) fn retire(&mut self, cx: &mut Context<Self>) -> Option<Entity<GuestReaderView>> {
        self.retired = true;
        self.read_serial += 1;
        self.updates = None;
        self.reset_projection(cx);
        self.reader.take()
    }

    fn toggle_piece(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.busy { return; }
        if let Some(p) = self.include.get_mut(i) {
            p.1 = !p.1;
            self.reset_projection(cx);
        }
    }

    fn toggle_right(&mut self, cx: &mut Context<Self>) {
        if self.busy { return; }
        self.right = if self.right == Right::Read { Right::Comment } else { Right::Read };
        self.reset_projection(cx);
    }

    pub(super) fn preview(&mut self, cx: &mut Context<Self>) {
        self.show_page(None, cx);
    }

    fn show_page(&mut self, change: Option<(usize, usize)>, cx: &mut Context<Self>) {
        let include: Vec<String> = self.include.iter().filter(|p| p.1).map(|p| p.0.clone()).collect();
        if include.is_empty() {
            self.notice = Some((tr("Choose at least one piece to share.", "Choisis au moins une pièce à partager.").into(), Tone::Warning));
            cx.notify();
            return;
        }
        let mut positions = self.pages.iter().map(|p| p.as_ref().map_or(0, |p| p.index)).collect::<Vec<_>>();
        if let Some((i, index)) = change {
            let Some(at) = positions.get_mut(i) else { return };
            *at = index;
        } else {
            positions.clear();
        }
        let (version, private) = (self.version.id.clone(), self.private.clone());
        self.run(
            None,
            move |s, store| {
                let preview = store.prepare(&**s.library(), s.who(), s.project(), &version, &include, &private)?;
                let pages = preview.pieces.iter().enumerate().map(|(i, piece)| {
                    piece.redactable.then(|| Page::read(&piece.bytes, positions.get(i).copied().unwrap_or(0))).transpose()
                }).collect::<Result<Vec<_>, _>>()?;
                Ok::<_, ShareError>((Arc::new(preview), pages))
            },
            |v, r, cx| match r {
                Ok((preview, pages)) => {
                    v.preview = Some(preview);
                    v.pages = pages;
                }
                Err(e) => {
                    v.reset_projection(cx);
                    v.notice = Some((e.to_string(), Tone::Danger));
                }
            },
            cx,
        );
    }

    pub(super) fn create(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.preview.clone() else { return };
        if self.busy { return; }
        self.retire_reader(cx);
        self.shown_link = None;
        let n = self.shares.len() + 1;
        let label = tr_format!("Guest {n}", "Invité {n}");
        let names: Vec<&str> = preview.pieces.iter().map(|p| p.name.as_str()).collect();
        let request = request_key(&[&self.nonce, right_code(self.right), &self.duration.to_string(), &label, &names.join("/")]);
        let grant = Grant { right: self.right, duration_ms: DURATIONS_MS[self.duration], label, endpoint: Endpoint::Simulation };
        self.run(
            None,
            move |s, store| store.create(&**s.library(), s.who(), &preview, &grant, &request),
            |v, r, _| match r {
                Ok(c) => match c.link {
                    Some(link) => {
                        v.created = Some((c.share.label.clone(), link));
                        v.shown_link = None;
                        v.notice = Some((
                            tr("Link created. It is shown only now: reveal it and copy it yourself.", "Lien créé. Il n’est montré que maintenant : affiche-le et copie-le toi-même.").into(),
                            Tone::Success,
                        ));
                    }
                    None => {
                        v.notice = Some((
                            tr("This link already exists. Its secret is not shown again: revoke it and share again if needed.", "Ce lien existe déjà. Son secret n’est plus montré : révoque-le et partage de nouveau si besoin.").into(),
                            Tone::Info,
                        ))
                    }
                },
                Err(e) => v.notice = Some((e.to_string(), Tone::Danger)),
            },
            cx,
        );
    }

    pub(super) fn revoke(&mut self, share: String, cx: &mut Context<Self>) {
        if self.busy { return; }
        let id = share.clone();
        if let Some(reader) = &self.reader
            && reader.read(cx).link.as_ref().is_some_and(|l| l.share() == share)
        {
            reader.update(cx, |r, cx| r.suspend(cx));
        }
        self.shown_link = None;
        self.run(
            Some(Update::Revoked(share.clone())),
            move |s, store| store.revoke(&**s.library(), s.who(), &id),
            move |v, r, cx| match r {
                Ok(changed) => {
                    v.revoke_view(&share, Refusal::Revoked, cx);
                    v.notice = Some((
                        if changed {
                            tr("Link revoked. Existing feedback is kept.", "Lien révoqué. Les retours reçus restent ici.")
                        } else {
                            tr("This link was already revoked.", "Ce lien était déjà révoqué.")
                        }
                        .into(),
                        Tone::Info,
                    ));
                }
                Err(e) => v.notice = Some((e.to_string(), Tone::Danger)),
            },
            cx,
        );
    }

    /// Montre le lien dans un champ : l'utilisateur le sélectionne et le copie lui-même.
    fn reveal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.retired || self.busy { return; }
        if self.shown_link.take().is_some() {
            cx.notify();
            return;
        }
        let Some((_, link)) = &self.created else { return };
        let url = link.url();
        self.shown_link = Some(cx.new(|cx| {
            let mut s = InputState::new(window, cx);
            s.set_value(url, window, cx);
            s
        }));
        cx.notify();
    }

    pub(super) fn open_reader(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.retired || self.busy { return; }
        let link = self.created.as_ref().map(|(_, l)| l.clone());
        if let Some(reader) = &self.reader
            && reader.read(cx).has_draft(cx)
        {
            reader.update(cx, |r, cx| {
                if let Some(link) = link && r.link.as_ref() == Some(&link)
                    && (!r.manual || r.pasted(cx).as_ref().ok() == Some(&link))
                {
                    r.visit(link, None, cx);
                } else {
                    r.retire(cx);
                }
            });
            return;
        }
        let store = self.store.clone();
        let reader = cx.new(|cx| GuestReaderView::new(store, window, cx));
        if let Some(link) = link {
            reader.update(cx, |r, cx| r.visit(link, None, cx));
        }
        self.reader = Some(reader);
        cx.notify();
    }
}

impl Render for ShareView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.weak_entity();
        let on = |f: fn(&mut ShareView, &mut Window, &mut Context<ShareView>)| -> RowClick {
            let me = me.clone();
            Box::new(move |w, cx| {
                let _ = me.update(cx, |v, cx| f(v, w, cx));
            })
        };
        let t = *cx.tokens();
        let n = self.version.number;
        let mut children: Vec<AnyElement> = vec![];
        children.push(row(
            "agents-sp-share-title",
            Lucide::Link2,
            tr_format!("Share v{n} with a guest", "Partager la v{n} avec un invité"),
            None,
            None,
            None,
            cx,
        ));
        children.push(note(
            tr(
                "Local simulation: links open only in the simulated guest reader on this computer. Nothing is sent.",
                "Simulation locale : les liens ne s’ouvrent que dans le lecteur invité simulé de ce poste. Rien n’est envoyé.",
            ),
            t.diag_warning,
            cx,
        ));

        // Pièces : un choix explicite, une image n'est jamais expurgée.
        for (i, (name, keep, text)) in self.include.iter().enumerate() {
            let view = me.clone();
            let prefix = if *keep { tr("Included", "Incluse") } else { tr("Excluded", "Exclue") };
            let suffix = if *text { String::new() } else { format!(" ({})", tr("not redacted", "non expurgée")) };
            children.push(button(
                format!("agents-sp-share-piece-{i}"),
                format!("{prefix} · {name}{suffix}"),
                !self.busy,
                Box::new(move |_, cx| {
                    let _ = view.update(cx, |v, cx| v.toggle_piece(i, cx));
                }),
                cx,
            ));
        }
        children.push(row(
            "agents-sp-share-right",
            if self.right == Right::Comment { Lucide::MessageSquare } else { Lucide::Eye },
            tr_format!("Right: {}", "Droit : {}", self.right.label()),
            None,
            Some(tr("Click to switch between read only and read and comment", "Clique pour passer de la lecture seule à la lecture et commentaire").into()),
            (!self.busy).then(|| {
                on(|v, _, cx| v.toggle_right(cx))
            }),
            cx,
        ));
        children.push(row(
            "agents-sp-share-duration",
            Lucide::Clock,
            tr_format!("Expires after: {}", "Expire après : {}", duration_label(self.duration)),
            None,
            Some(tr("Click to change the duration", "Clique pour changer la durée").into()),
            (!self.busy).then(|| {
                on(|v, _, cx| {
                    v.duration = (v.duration + 1) % DURATIONS_MS.len();
                    v.reset_projection(cx);
                })
            }),
            cx,
        ));
        children.push(
            div()
                .flex()
                .flex_wrap()
                .gap(px(6.0))
                .mx(px(6.0))
                .my(px(4.0))
                .child(button("agents-sp-share-preview", tr("Preview guest view", "Aperçu de la vue invitée"), !self.busy, on(|v, _, cx| v.preview(cx)), cx))
                .child(button(
                    "agents-sp-share-create",
                    tr("Create link", "Créer le lien"),
                    !self.busy && self.preview.is_some(),
                    on(|v, _, cx| v.create(cx)),
                    cx,
                ))
                .child(button("agents-sp-share-reader", tr("Simulated guest reader", "Lecteur invité simulé"), !self.busy, on(|v, w, cx| v.open_reader(w, cx)), cx))
                .into_any_element(),
        );

        if let Some(preview) = &self.preview {
            children.push(note(tr_format!("Guest view · v{} · {}", "Vue invitée · v{} · {}", preview.number, preview.title), t.fg_muted, cx));
            for (i, p) in preview.pieces.iter().enumerate() {
                match self.pages.get(i).and_then(Option::as_ref) {
                    Some(page) => {
                        let count = p.redactions;
                        let title = tr_format!("{} · {count} passage(s) redacted", "{} · {count} passage(s) expurgé(s)", p.name);
                        let view = me.clone();
                        children.push(page.render(format!("agents-sp-share-preview-{i}"), title, self.busy, move |index, cx| {
                            let _ = view.update(cx, |v, cx| v.show_page(Some((i, index)), cx));
                        }, cx));
                    }
                    None => {
                        let size = p.bytes.len();
                        children.push(note(tr_format!("{} · {size} bytes, shared as is", "{} · {size} octets, partagée telle quelle", p.name), t.fg_soft, cx));
                    }
                }
            }
            if !preview.left_out.is_empty() {
                children.push(note(tr_format!("Not shared: {}", "Non partagé : {}", preview.left_out.join(", ")), t.fg_muted, cx));
            }
        }

        if let Some((label, link)) = &self.created {
            children.push(note(tr_format!("Link for {label}: {}", "Lien pour {label} : {}", link.masked()), t.fg_soft, cx));
            children.push(
                div()
                    .flex()
                    .gap(px(6.0))
                    .mx(px(6.0))
                    .my(px(2.0))
                    .child(button(
                        "agents-sp-share-reveal",
                        if self.shown_link.is_some() { tr("Hide link", "Masquer le lien") } else { tr("Show link to copy", "Afficher le lien à copier") },
                        !self.busy,
                        on(|v, w, cx| v.reveal(w, cx)),
                        cx,
                    ))
                    .into_any_element(),
            );
            if let Some(input) = &self.shown_link {
                children.push(field("agents-sp-share-link", tr("Select and copy this link", "Sélectionne et copie ce lien"), input, window, cx));
            }
        }

        if self.busy {
            children.push(note(tr("Working…", "En cours…"), t.fg_muted, cx));
        }
        children.extend(notice_el("agents-sp-share-notice", &self.notice, cx));

        if !self.shares.is_empty() {
            children.push(note(tr("Guest links", "Liens invités"), t.fg_muted, cx));
        }
        for (i, s) in self.shares.iter().enumerate() {
            let count = s.comments;
            let caption = match s.state {
                State::Active => tr_format!("Expires {}", "Expire le {}", date_label(s.expires_ms)),
                _ => s.state.label().to_owned(),
            };
            let trailing = (s.state == State::Active && !self.busy).then(|| {
                let (view, id) = (me.clone(), s.id.clone());
                small(
                    SharedString::from(format!("agents-sp-share-revoke-{i}")),
                    Lucide::Ban,
                    14.,
                    tr_format!("Revoke the link for {}", "Révoquer le lien de {}", s.label).into(),
                    move |_, cx| {
                        let id = id.clone();
                        let _ = view.update(cx, |v, cx| v.revoke(id, cx));
                    },
                    cx,
                )
            });
            children.push(row(
                format!("agents-sp-share-link-{i}"),
                if s.state == State::Active { Lucide::Link2 } else { Lucide::Lock },
                tr_format!("{} · {} · {} · {count} comment(s)", "{} · {} · {} · {count} commentaire(s)", s.label, s.right.label(), s.state.label()),
                trailing,
                Some(caption.into()),
                None,
                cx,
            ));
        }
        if !self.comments.is_empty() {
            children.push(note(tr_format!("Feedback on v{n}", "Retours sur la v{n}"), t.fg_muted, cx));
            for (i, c) in self.comments.iter().enumerate() {
                children.push(
                    div()
                        .id(SharedString::from(format!("agents-sp-share-comment-{i}")))
                        .role(gpui_kit::Role::Label)
                        .child(note(comment_line(&c.author, &c.zone.piece, &c.body), t.fg_soft, cx))
                        .into_any_element(),
                );
            }
        }
        if let Some(reader) = &self.reader {
            children.push(reader.clone().into_any_element());
        }
        frame("agents-sp-share", children, cx)
    }
}

// ---------- lecteur invité simulé ----------

/// Le lecteur d'un invité, simulé sur ce poste : il ne connaît que le dossier des partages et
/// le lien. Un refus garde le brouillon dans son champ, à copier localement.
pub(crate) struct GuestReaderView {
    store: Arc<ShareStore>,
    link_input: Entity<InputState>,
    // Le lien remis par la fiche n'entre jamais dans le champ de saisie.
    link: Option<GuestLink>,
    manual: bool,
    retired: bool,
    page: Option<GuestPage>,
    texts: Vec<(String, Page)>,
    zone: usize,
    draft: Entity<InputState>,
    notice: Option<(String, Tone)>,
    busy: bool,
    generation: u64,
    expiry: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

impl GuestReaderView {
    fn new(store: Arc<ShareStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let link_input = cx.new(|cx| InputState::new(window, cx).masked(true)
            .placeholder(tr("Paste a guest link", "Colle un lien invité")));
        let draft = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Your comment (Enter to send)", "Ton commentaire (Entrée pour envoyer)")));
        let subscriptions = [
            cx.subscribe_in(&link_input, window, |this, _, e: &InputEvent, _, cx| match e {
                InputEvent::PressEnter { .. } => this.open_link(cx),
                InputEvent::Change => this.link_edited(cx),
                _ => {}
            }),
            cx.subscribe_in(&draft, window, |this, _, e: &InputEvent, window, cx| match e {
                InputEvent::PressEnter { .. } => this.submit(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
        ];
        Self {
            store, link_input, link: None, manual: false, retired: false, page: None, texts: vec![], zone: 0,
            draft, notice: None, busy: false, generation: 0, expiry: None, _subscriptions: subscriptions,
        }
    }

    pub(super) fn has_draft(&self, cx: &App) -> bool {
        !self.draft.read(cx).value().is_empty()
    }

    /// Une réponse déjà lancée ne doit jamais rouvrir une ancienne projection.
    fn suspend(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.expiry = None;
        self.busy = false;
        self.page = None;
        self.texts.clear();
        cx.notify();
    }

    fn keep_draft(&mut self) {
        self.notice = Some((tr(
            "Unsent comment for the previous link. Copy and clear it before changing recipients.",
            "Ce commentaire non envoyé concerne le lien précédent. Copie-le puis efface-le avant de changer de destinataire.",
        ).into(), Tone::Warning));
    }

    fn retire(&mut self, cx: &mut Context<Self>) -> bool {
        self.suspend(cx);
        self.retired = true;
        self.link = None;
        self.keep_draft();
        self.has_draft(cx)
    }

    fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy { return; }
        self.draft.update(cx, |d, cx| d.set_value("", window, cx));
        if self.page.is_none() {
            self.link = None;
            self.notice = None;
        }
        cx.notify();
    }

    fn refused(&mut self, r: Refusal, cx: &mut Context<Self>) {
        self.suspend(cx);
        let mut text = r.to_string();
        if matches!(r, Refusal::Unavailable | Refusal::Busy) {
            text.push(' ');
            text.push_str(tr("Reopen the same link to try again.", "Rouvre le même lien pour réessayer."));
        }
        if self.has_draft(cx) {
            text.push(' ');
            text.push_str(tr("Your draft is kept below: copy it before closing.", "Ton brouillon reste ci-dessous : copie-le avant de fermer."));
        }
        self.notice = Some((text, Tone::Danger));
    }

    fn pasted(&self, cx: &App) -> Result<GuestLink, Refusal> {
        GuestLink::parse(self.link_input.read(cx).value().as_ref())
    }

    fn link_edited(&mut self, cx: &mut Context<Self>) {
        self.manual = true;
        if self.link.is_some() && self.pasted(cx).as_ref().ok() == self.link.as_ref() { return; }
        self.suspend(cx);
        self.notice = None;
        if self.has_draft(cx) {
            self.keep_draft();
        } else {
            self.link = None;
        }
    }

    fn open_link(&mut self, cx: &mut Context<Self>) {
        if self.retired { return; }
        if !self.manual && self.link_input.read(cx).value().is_empty()
            && let Some(link) = self.link.clone()
        {
            self.visit(link, None, cx);
            return;
        }
        self.manual = true;
        match self.pasted(cx) {
            Ok(link) => self.visit(link, None, cx),
            Err(r) => self.refused(r, cx),
        }
    }

    fn expire_at(&mut self, expires_ms: i64, cx: &mut Context<Self>) {
        let delay = expires_ms.saturating_sub(self.store.now());
        if delay <= 0 {
            self.refused(Refusal::Expired, cx);
            return;
        }
        let generation = self.generation;
        let timer = cx.background_executor().timer(Duration::from_millis(delay as u64));
        self.expiry = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |v, cx| {
                if v.generation == generation {
                    v.refused(Refusal::Expired, cx);
                }
            });
        }));
    }

    /// Pas de lecture dans le dépôt. Chaque page repasse par les contrôles
    /// de la projection figée, même pour revenir à la page précédente.
    fn visit(&mut self, link: GuestLink, change: Option<(String, usize)>, cx: &mut Context<Self>) {
        if self.retired { return; }
        if self.link.as_ref() != Some(&link) {
            self.suspend(cx);
            if self.has_draft(cx) {
                self.keep_draft();
                return;
            }
            self.zone = 0;
        } else if self.busy {
            return;
        }
        let mut positions = HashMap::new();
        if let Some((name, index)) = change {
            if self.page.is_none() || !self.texts.iter().any(|(n, _)| n == &name) { return; }
            positions.extend(self.texts.iter().map(|(n, p)| (n.clone(), p.index)));
            positions.insert(name, index);
        }
        self.link = Some(link.clone());
        self.busy = true;
        self.notice = None;
        cx.notify();
        let generation = self.generation;
        let store = self.store.clone();
        let task = cx.background_executor().spawn(async move {
            let page = store.open(&link)?;
            let mut texts = Vec::new();
            for p in page.pieces.iter().filter(|p| texty(&p.name, &p.media)) {
                let bytes = store.read(&link, &p.name)?;
                let position = positions.get(&p.name).copied().unwrap_or(0);
                texts.push((p.name.clone(), Page::read(&bytes, position)?));
            }
            let after = store.open(&link)?;
            if !same_grant(&page, &after) { return Err(Refusal::NotFound); }
            Ok((after, texts))
        });
        cx.spawn(async move |this, cx| {
            let opened = task.await;
            let _ = this.update(cx, |v, cx| {
                if generation != v.generation { return; }
                v.busy = false;
                match opened {
                    Ok((page, texts)) => {
                        if v.page.as_ref().is_some_and(|old| !same_grant(old, &page)) {
                            v.refused(Refusal::NotFound, cx);
                            return;
                        }
                        v.zone = v.zone.min(page.pieces.len().saturating_sub(1));
                        let deadline = page.expires_ms;
                        v.page = Some(page);
                        v.texts = texts;
                        v.expire_at(deadline, cx);
                    }
                    Err(r) => v.refused(r, cx),
                }
                cx.notify();
            });
        }).detach();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(link), Some(page)) = (self.link.clone(), &self.page) else { return };
        let body = self.draft.read(cx).value().to_string();
        if body.trim().is_empty() || self.busy || self.retired { return; }
        if self.manual && self.pasted(cx).as_ref().ok() != Some(&link) {
            self.link_edited(cx);
            return;
        }
        if page.right != Right::Comment {
            self.refused(Refusal::ReadOnly, cx);
            return;
        }
        let Some(piece) = page.pieces.get(self.zone).map(|p| p.name.clone()) else { return };
        let request = request_key(&[link.share(), &piece, body.trim()]);
        let draft = CommentDraft { zone: Zone { piece, lines: None }, body: body.clone(), request };
        self.busy = true;
        self.notice = None;
        cx.notify();
        let generation = self.generation;
        let store = self.store.clone();
        let bus = signals(cx);
        let change = Change(store.clone(), Update::Comment(link.share().to_owned()));
        let task = cx.background_executor().spawn(async move {
            let posted: Result<Posted, Refusal> = store.comment(&link, &draft);
            let page = posted.is_ok().then(|| store.open(&link));
            (posted, page)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (posted, page) = task.await;
            if posted.is_ok() {
                bus.update(cx, |_, cx| cx.emit(change));
            }
            let _ = this.update_in(cx, |v, window, cx| {
                if generation != v.generation { return; }
                v.busy = false;
                match posted {
                    Ok(p) => {
                        if v.draft.read(cx).value().as_str() == body {
                            v.draft.update(cx, |d, cx| d.set_value("", window, cx));
                        }
                        v.notice = Some((
                            if p.deduplicated {
                                tr("Already received. Nothing was added.", "Déjà reçu. Rien n’a été ajouté.")
                            } else {
                                tr("Comment sent on this version.", "Commentaire envoyé sur cette version.")
                            }.into(),
                            Tone::Success,
                        ));
                        match page {
                            Some(Ok(page)) if v.page.as_ref().is_some_and(|old| same_grant(old, &page)) => v.page = Some(page),
                            Some(Err(r)) => v.refused(r, cx),
                            _ => v.refused(Refusal::NotFound, cx),
                        }
                    }
                    Err(r) => v.refused(r, cx),
                }
                cx.notify();
            });
        }).detach();
    }
}

fn same_grant(a: &GuestPage, b: &GuestPage) -> bool {
    a.number == b.number && a.title == b.title && a.right == b.right && a.label == b.label
        && a.expires_ms == b.expires_ms && a.pieces == b.pieces
}

impl Render for GuestReaderView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.weak_entity();
        let on = |f: fn(&mut GuestReaderView, &mut Window, &mut Context<GuestReaderView>)| -> RowClick {
            let me = me.clone();
            Box::new(move |w, cx| {
                let _ = me.update(cx, |v, cx| f(v, w, cx));
            })
        };
        let t = *cx.tokens();
        if self.retired && !self.has_draft(cx) { return div().into_any_element(); }
        let mut children: Vec<AnyElement> = if self.retired { vec![] } else { vec![
            row("agents-guest-title", Lucide::Eye, tr("Simulated guest reader", "Lecteur invité simulé"), None, None, None, cx),
            note(
                tr(
                    "Local test only: it opens links created on this computer and has no access to the project, the thread or the tools.",
                    "Test local uniquement : il ouvre les liens créés sur ce poste, sans accès au projet, au fil ni aux outils.",
                ),
                t.diag_warning,
                cx,
            ),
            field("agents-guest-link", tr("Guest link", "Lien invité"), &self.link_input, window, cx),
            div()
                .flex()
                .mx(px(6.0))
                .my(px(2.0))
                .child(button("agents-guest-open", tr("Open", "Ouvrir"), !self.busy, on(|v, _, cx| v.open_link(cx)), cx))
                .into_any_element(),
        ] };
        if let Some(page) = &self.page {
            children.push(row(
                "agents-guest-version",
                Lucide::Files,
                format!("v{} · {}", page.number, page.title),
                Some(muted(page.right.label(), cx)),
                Some(tr_format!("Shared with {} · expires {}", "Partagée avec {} · expire le {}", page.label, date_label(page.expires_ms)).into()),
                None,
                cx,
            ));
            for (i, p) in page.pieces.iter().enumerate() {
                match self.texts.iter().find(|(n, _)| n == &p.name) {
                    Some((name, text)) => {
                        let view = me.clone();
                        let name = name.clone();
                        let generation = self.generation;
                        children.push(text.render(format!("agents-guest-piece-{i}"), name.clone(), self.busy, move |index, cx| {
                            let _ = view.update(cx, |v, cx| {
                                if generation == v.generation && let Some(link) = v.link.clone() {
                                    v.visit(link, Some((name.clone(), index)), cx);
                                }
                            });
                        }, cx));
                    }
                    None => {
                        let size = p.size;
                        children.push(note(tr_format!("{} · {size} bytes", "{} · {size} octets", p.name), t.fg_soft, cx));
                    }
                }
            }
            for (i, c) in page.comments.iter().enumerate() {
                children.push(
                    div()
                        .id(SharedString::from(format!("agents-guest-comment-{i}")))
                        .role(gpui_kit::Role::Label)
                        .child(note(comment_line(&c.author, &c.zone.piece, &c.body), t.fg_soft, cx))
                        .into_any_element(),
                );
            }
            if page.right == Right::Read {
                children.push(note(Right::Read.label(), t.fg_muted, cx));
            } else if let Some(piece) = page.pieces.get(self.zone) {
                let count = page.pieces.len();
                children.push(row(
                    "agents-guest-zone",
                    Lucide::MessageSquare,
                    tr_format!("Comment on: {}", "Commenter : {}", piece.name),
                    None,
                    Some(tr("Click to choose another piece", "Clique pour choisir une autre pièce").into()),
                    (count > 1).then(|| {
                        on(|v, _, cx| {
                            let count = v.page.as_ref().map_or(1, |p| p.pieces.len().max(1));
                            v.zone = (v.zone + 1) % count;
                            cx.notify();
                        })
                    }),
                    cx,
                ));
            }
        }
        // Le brouillon reste visible après un refus, pour être copié.
        if self.page.is_some() || self.has_draft(cx) {
            children.push(field("agents-guest-draft", tr("Comment", "Commentaire"), &self.draft, window, cx));
            let can_send = !self.busy && self.page.as_ref().is_some_and(|p| p.right == Right::Comment);
            if can_send {
                children.push(button("agents-guest-send", tr("Send", "Envoyer"), true, on(|v, w, cx| v.submit(w, cx)), cx));
            }
            if self.has_draft(cx) && !self.busy && !can_send {
                children.push(button("agents-guest-discard", tr("Clear draft", "Effacer le brouillon"), true, on(|v, w, cx| v.discard(w, cx)), cx));
            }
        }
        children.extend(notice_el("agents-guest-notice", &self.notice, cx));
        frame("agents-guest-reader", children, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::harness::guest::REDACTED;
    use inser_core::i18n::{Language, with_language};
    use inser_core::store::guest::GUEST_DIR;
    use inser_core::store::library::{Access, Draft, DraftPiece, Origin, Source, VersionAuthority as _};

    const FOLDER: &str = "/fictif/projet-partage";

    // La vraie fiche défile. Conserver cette contrainte pour cliquer les
    // deux paginations, y compris au bas du lecteur dans une colonne étroite.
    struct Column {
        owner: Entity<ShareView>,
        scroll: gpui_kit::ScrollHandle,
    }

    impl Render for Column {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().id("guest-test-column").size_full().flex().flex_col().overflow_y_scroll()
                .track_scroll(&self.scroll).child(self.owner.clone())
        }
    }

    struct Opened {
        _dir: tempfile::TempDir,
        scroll: gpui_kit::ScrollHandle,
        window: gpui_kit::AnyWindowHandle,
        owner: Entity<ShareView>,
        reader: Entity<GuestReaderView>,
        link: GuestLink,
    }

    impl Opened {
        fn version_two(cx: &mut gpui_kit::TestAppContext) -> Self {
            use gpui_kit::test::TestWindowExt as _;
            let dir = tempfile::tempdir().unwrap();
            let lib = Arc::new(Library::open(&dir.path().join("library")).unwrap());
            let session = LibrarySession::open(lib.clone(), FOLDER).unwrap();
            let first = publish(&lib, &session, None, "v1", "Première version", b"v1");
            let body = (1..=43).map(|i| format!("IRIS {i:02}")).collect::<Vec<_>>().join("\n");
            let version = publish(&lib, &session, Some(&first), "v2", &body, b"v2");
            let store = Arc::new(ShareStore::at(&lib.root().join(GUEST_DIR)).unwrap());
            let scroll = gpui_kit::ScrollHandle::new();
            let (window, column) = cx.update(|cx| {
                gpui_kit::init(cx);
                inser_ui::appearance::init(None, None, cx);
                inser_agents::persist::set_storage(cx, inser_agents::persist::Storage::memory());
                inser_agents::compose::storage::set_local_store(cx, inser_agents::compose::storage::LocalStore::memory());
                inser_agents_ui::init(cx);
                let options = gpui_kit::WindowOptions {
                    window_bounds: Some(gpui_kit::WindowBounds::Windowed(gpui_kit::Bounds {
                        origin: Default::default(), size: gpui_kit::size(px(390.), px(750.)),
                    })),
                    ..Default::default()
                };
                gpui_kit::open_window(options, cx, |_, cx| {
                    let owner = cx.new(|_| ShareView::new(session.clone(), store, version.clone(), vec![], "pagination".into()));
                    cx.new(|_| Column { owner, scroll: scroll.clone() })
                }).unwrap()
            });
            let owner = column.read_with(cx, |v, _| v.owner.clone());
            owner.update(cx, |v, cx| {
                v.right = Right::Comment;
                v.preview(cx);
            });
            cx.run_until_parked();
            owner.update(cx, |v, cx| v.create(cx));
            cx.run_until_parked();
            let link = owner.read_with(cx, |v, _| v.created.clone().unwrap().1);
            publish(&lib, &session, Some(&version), "v3", "VERSION TROIS PRIVÉE", b"v3");
            cx.update_window(window, |_, w, cx| owner.update(cx, |v, cx| v.open_reader(w, cx))).unwrap();
            cx.run_until_parked();
            let reader = owner.read_with(cx, |v, _| v.reader.clone().unwrap());
            assert_eq!(reader.read_with(cx, |r, _| r.page.as_ref().unwrap().number), 2);
            cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
            Self { _dir: dir, scroll, window, owner, reader, link }
        }

        fn click(&self, cx: &mut gpui_kit::TestAppContext, id: &'static str) {
            use gpui_kit::test::TestWindowExt as _;
            cx.update_window(self.window, |_, w, cx| {
                w.render_frame(cx);
                let mut offset = self.scroll.offset();
                offset.y += self.scroll.bounds().center().y - w.find(id).bounds().center().y;
                self.scroll.set_offset(offset);
                w.refresh();
                w.render_frame(cx);
                w.click(id, cx);
            }).unwrap();
            cx.run_until_parked();
            cx.update_window(self.window, |_, w, cx| w.render_frame(cx)).unwrap();
        }

        fn write(&self, cx: &mut gpui_kit::TestAppContext, text: &str, send: bool) {
            cx.update_window(self.window, |_, w, cx| self.reader.update(cx, |r, cx| {
                r.draft.update(cx, |i, cx| i.set_value(text.to_owned(), w, cx));
                if send { r.submit(w, cx); }
            })).unwrap();
            cx.run_until_parked();
        }
    }

    #[gpui_kit::test]
    fn guest_pagination_preview_and_reader_reach_the_end_of_v2(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let opened = Opened::version_two(cx);
        cx.update_window(opened.window, |_, w, _| {
            assert!(w.try_find("agents-sp-share-preview-0-next").is_some());
            assert!(w.try_find("agents-guest-piece-0-next").is_some());
        }).unwrap();
        opened.click(cx, "agents-sp-share-preview-0-next");
        let preview = |cx: &mut gpui_kit::TestAppContext| opened.owner.read_with(cx, |v, _| v.pages[0].as_ref().unwrap().content.clone());
        let shown = |cx: &mut gpui_kit::TestAppContext| opened.reader.read_with(cx, |r, _| r.texts[0].1.content.clone());
        let last = "IRIS 41\nIRIS 42\nIRIS 43";
        assert_eq!(preview(cx), last);
        assert_eq!(shown(cx).lines().count(), 40);
        opened.click(cx, "agents-guest-piece-0-next");
        assert_eq!(shown(cx), last);
        cx.update_window(opened.window, |_, w, _| {
            assert_eq!(w.find("agents-guest-piece-0-page").label(), Some("Page 2 of 2"));
            assert!(w.try_find("agents-guest-piece-0-next").is_none());
        }).unwrap();
        opened.click(cx, "agents-guest-piece-0-prev");
        assert_eq!(shown(cx).lines().next(), Some("IRIS 01"));
        assert_eq!(preview(cx), last);
        opened.click(cx, "agents-sp-share-preview-0-prev");
        assert_eq!(preview(cx), shown(cx));
    }

    #[gpui_kit::test]
    fn guest_pagination_creation_keeps_the_secret_out_of_the_input(cx: &mut gpui_kit::TestAppContext) {
        let opened = Opened::version_two(cx);
        assert!(opened.reader.read_with(cx, |r, cx| r.link_input.read(cx).value().is_empty()));
    }

    #[gpui_kit::test]
    fn guest_pagination_feedback_updates_the_owner_after_admission(cx: &mut gpui_kit::TestAppContext) {
        let opened = Opened::version_two(cx);
        opened.write(cx, "Premier", true);
        assert_eq!(opened.owner.read_with(cx, |v, _| (v.shares[0].comments, v.comments.len())), (1, 1));
    }

    #[gpui_kit::test]
    fn guest_pagination_revoke_retires_content_and_keeps_draft_without_a_second_send(cx: &mut gpui_kit::TestAppContext) {
        let opened = Opened::version_two(cx);
        opened.write(cx, "Reste ici", false);
        opened.reader.update(cx, |r, cx| r.visit(opened.link.clone(), Some(("rapport.md".into(), 1)), cx));
        opened.owner.update(cx, |v, cx| v.revoke(opened.link.share().to_owned(), cx));
        cx.run_until_parked();
        assert!(opened.reader.read_with(cx, |r, _| r.page.is_none() && r.texts.is_empty()));
        assert_eq!(opened.reader.read_with(cx, |r, cx| r.draft.read(cx).value().to_string()), "Reste ici");
        assert!(opened.owner.read_with(cx, |v, _| v.comments.is_empty()));
    }

    #[gpui_kit::test]
    fn guest_pagination_retains_a_draft_only_for_the_same_recipient_after_retry(cx: &mut gpui_kit::TestAppContext) {
        let opened = Opened::version_two(cx);
        let other = opened.owner.read_with(cx, |v, _| {
            let grant = Grant { label: "Autre".into(), right: Right::Comment, duration_ms: DURATIONS_MS[0], endpoint: Endpoint::Simulation };
            v.store.create(&**v.session.library(), v.session.who(), v.preview.as_ref().unwrap(), &grant, "autre").unwrap().link.unwrap()
        });
        opened.write(cx, "Texte non envoyé", false);
        opened.reader.update(cx, |r, cx| {
            r.refused(Refusal::Unavailable, cx);
            assert!(r.page.is_none() && r.texts.is_empty());
            r.open_link(cx);
        });
        cx.run_until_parked();
        assert!(opened.reader.read_with(cx, |r, cx| r.page.is_some() && r.has_draft(cx)));
        cx.update_window(opened.window, |_, w, cx| opened.reader.update(cx, |r, cx| {
            r.link_input.update(cx, |i, cx| {
                i.set_value(other.url(), w, cx);
                cx.emit(InputEvent::Change);
            });
        })).unwrap();
        assert!(opened.reader.read_with(cx, |r, _| r.page.is_none() && r.texts.is_empty()));
        opened.reader.update(cx, |r, cx| r.open_link(cx));
        cx.run_until_parked();
        assert!(opened.reader.read_with(cx, |r, cx| r.page.is_none() && r.has_draft(cx)));
        opened.click(cx, "agents-guest-discard");
        opened.click(cx, "agents-guest-open");
        assert!(opened.reader.read_with(cx, |r, cx| {
            !r.has_draft(cx) && r.page.as_ref().is_some_and(|p| p.label == "Autre" && p.comments.is_empty())
        }));
    }

    #[gpui_kit::test]
    fn guest_pagination_right_change_and_external_revocation_drop_previous_pages(cx: &mut gpui_kit::TestAppContext) {
        let opened = Opened::version_two(cx);
        opened.write(cx, "En attente", false);
        let (store, session) = opened.owner.read_with(cx, |v, _| (v.store.clone(), v.session.clone()));
        store.revoke(&**session.library(), session.who(), opened.link.share()).unwrap();
        opened.click(cx, "agents-guest-piece-0-next");
        assert!(opened.reader.read_with(cx, |r, cx| r.page.is_none() && r.texts.is_empty() && r.has_draft(cx)));
        opened.click(cx, "agents-sp-share-right");
        assert!(opened.owner.read_with(cx, |v, _| {
            v.right == Right::Read && v.preview.is_none() && v.created.is_none() && v.shown_link.is_none()
        }));
        assert!(opened.reader.read_with(cx, |r, cx| r.retired && r.link.is_none() && r.has_draft(cx)));
    }

    #[gpui_kit::test]
    fn guest_pagination_revocation_reaches_another_reader_even_after_owner_closed(cx: &mut gpui_kit::TestAppContext) {
        let opened = Opened::version_two(cx);
        let (session, version, store) = opened.owner.read_with(cx, |v, _| (v.session.clone(), v.version.clone(), v.store.clone()));
        let second = cx.update(|cx| cx.new(|_| ShareView::new(session, store, version, vec![], "other-window".into())));
        cx.update_window(opened.window, |_, w, cx| second.update(cx, |s, cx| {
            s.refresh(cx);
            s.created = Some(("Guest 1".into(), opened.link.clone()));
            s.open_reader(w, cx);
        })).unwrap();
        cx.run_until_parked();
        let other = second.read_with(cx, |s, _| s.reader.clone().unwrap());
        assert!(other.read_with(cx, |r, _| r.page.is_some()));
        opened.owner.update(cx, |v, cx| {
            v.revoke(opened.link.share().to_owned(), cx);
            v.retire(cx);
        });
        cx.run_until_parked();
        assert!(other.read_with(cx, |r, _| r.page.is_none() && r.texts.is_empty()));
        assert!(second.read_with(cx, |s, _| s.shares[0].state == State::Revoked && s.created.is_none()));
    }

    #[gpui_kit::test]
    fn guest_pagination_late_acknowledgment_preserves_the_next_comment(cx: &mut gpui_kit::TestAppContext) {
        let opened = Opened::version_two(cx);
        opened.write(cx, "Premier", false);
        cx.update_window(opened.window, |_, w, cx| opened.reader.update(cx, |r, cx| {
            r.submit(w, cx);
            r.draft.update(cx, |i, cx| i.set_value("Nouveau brouillon", w, cx));
        })).unwrap();
        cx.run_until_parked();
        assert_eq!(opened.reader.read_with(cx, |r, cx| r.draft.read(cx).value().to_string()), "Nouveau brouillon");
        assert_eq!(opened.owner.read_with(cx, |v, _| v.comments.iter().map(|c| c.body.clone()).collect::<Vec<_>>()), ["Premier"]);
        opened.reader.update(cx, |r, cx| r.expire_at(r.store.now(), cx));
        assert!(opened.reader.read_with(cx, |r, cx| r.page.is_none() && r.texts.is_empty() && r.has_draft(cx)));
    }

    #[gpui_kit::test]
    fn guest_pagination_version_switch_cancels_pending_open_and_isolates_draft(cx: &mut gpui_kit::TestAppContext) {
        let opened = Opened::version_two(cx);
        let (session, version) = opened.owner.read_with(cx, |v, _| (v.session.clone(), v.version.clone()));
        let history = session.history(&version.document).unwrap();
        let third = history.iter().find(|e| e.version.number == 3).unwrap().version.clone();
        let library = cx.update(|cx| cx.new(|_| {
            let mut view = LibraryView::new("source", "test");
            view.expanded = true;
            view.session = Opening::Ready(session);
            view.open = Some((version.document.clone(), history));
            view.share = Some(opened.owner.clone());
            view
        }));
        opened.write(cx, "Brouillon de la v2", false);
        library.update(cx, |v, cx| v.open_share(third.clone(), cx));
        cx.run_until_parked();
        assert!(library.read_with(cx, |v, _| v.share.is_none() && v.retained.is_some()));
        assert!(opened.reader.read_with(cx, |r, cx| r.retired && r.page.is_none() && r.has_draft(cx)));
        cx.update_window(opened.window, |_, w, cx| opened.reader.update(cx, |r, cx| r.discard(w, cx))).unwrap();
        library.update(cx, |v, cx| {
            v.open_share(version.clone(), cx);
            v.open_share(third.clone(), cx);
        });
        cx.run_until_parked();
        assert!(library.read_with(cx, |v, cx| {
            v.retained.is_none() && v.share.as_ref().is_some_and(|s| s.read(cx).version_id() == &third.id && s.read(cx).reader.is_none())
        }));
    }

    fn publish(lib: &Library, s: &LibrarySession, parent: Option<&Version>, request: &str, text: &str, png: &[u8]) -> Version {
        let piece = |name: &str, media: &str, bytes: &[u8]| DraftPiece { name: name.into(), media: media.into(), source: Source::Bytes(bytes.to_vec()) };
        lib.publish(
            s.who(),
            Draft {
                project: s.project().clone(),
                document: parent.map(|v| v.document.clone()),
                parent: parent.map(|v| v.id.clone()),
                title: "Rapport de livraison".into(),
                category: String::new(),
                access: Access::Project,
                origin: Origin::Thread { task: "t-fictive".into(), message: request.into() },
                pieces: vec![piece("rapport.md", "text/markdown", text.as_bytes()), piece("figure.png", "image/png", png)],
                request: request.into(),
            },
        )
        .unwrap()
        .version
    }

    /// Fixture rendue : une bibliothèque et des partages jetables, deux invités fictifs (lecteur
    /// et commentateur) sur la v2, une v3 publiée ensuite, un commentaire dupliqué, une
    /// révocation pendant la saisie, rendus en anglais puis en français.
    #[gpui_kit::test]
    fn guest_share_view_and_simulated_reader_render_share_comment_and_refuse(cx: &mut gpui_kit::TestAppContext) {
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
        });
        let lib = Arc::new(Library::open(&dir.path().join("library").join("profil-fictif")).unwrap());
        let session = LibrarySession::open(lib.clone(), FOLDER).unwrap();
        let v1 = publish(&lib, &session, None, "r1", "Rapport v1", b"png v1");
        let v2 = publish(&lib, &session, Some(&v1), "r2", &format!("Rapport v2\nSources : {FOLDER}/notes.md"), b"png v2");
        let store = Arc::new(ShareStore::at(&lib.root().join(GUEST_DIR)).unwrap());
        let private = vec![FOLDER.to_owned(), "t-fictive".to_owned(), session.who().to_string()];
        let (window, view) = cx.update(|cx| {
            gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| ShareView::new(session.clone(), store.clone(), v2.clone(), private, "fixture".into()))).unwrap()
        });
        let render = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
            cx.run_until_parked();
        };
        let notice = |cx: &mut gpui_kit::TestAppContext| view.read_with(cx, |v, _| v.notice.as_ref().map(|n| n.0.clone()));
        render(cx);

        // Par défaut : le texte est retenu, l'image (non expurgée) ne l'est pas, lecture seule.
        let (include, right) = view.read_with(cx, |v, _| (v.include.clone(), v.right));
        assert_eq!(include, [("rapport.md".to_owned(), true, true), ("figure.png".to_owned(), false, false)]);
        assert_eq!(right, Right::Read);
        // Pas de lien sans aperçu.
        view.update(cx, |v, cx| v.create(cx));
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.created.is_none()));

        // Aperçu exact, expurgé, puis lien commentateur avec l'image.
        view.update(cx, |v, cx| {
            v.toggle_piece(1, cx);
            v.preview(cx);
        });
        cx.run_until_parked();
        let text = view.read_with(cx, |v, _| v.preview.as_ref().unwrap().pieces[0].text().unwrap());
        assert!(text.contains(REDACTED) && !text.contains(FOLDER), "{text}");
        render(cx);
        view.update(cx, |v, cx| {
            v.right = Right::Comment;
            v.create(cx);
        });
        cx.run_until_parked();
        assert_eq!(notice(cx).as_deref(), Some("Link created. It is shown only now: reveal it and copy it yourself."));
        let commenter = view.read_with(cx, |v, _| v.created.clone().unwrap().1);
        // Le lien n'est montré qu'à la demande, dans un champ à copier soi-même.
        cx.update_window(window, |_, w, cx| view.update(cx, |v, cx| v.reveal(w, cx))).unwrap();
        let shown = view.read_with(cx, |v, cx| v.shown_link.as_ref().unwrap().read(cx).value().to_string());
        assert_eq!(shown, commenter.url());
        render(cx);

        // Second invité, lecteur.
        view.update(cx, |v, cx| {
            v.right = Right::Read;
            v.create(cx);
        });
        cx.run_until_parked();
        let reader_link = view.read_with(cx, |v, _| v.created.clone().unwrap().1);
        assert_ne!(reader_link, commenter);
        let shares = view.read_with(cx, |v, _| v.shares.clone());
        let mut listed: Vec<(&str, Right)> = shares.iter().map(|s| (s.label.as_str(), s.right)).collect();
        listed.sort_by_key(|(label, _)| *label);
        assert_eq!(listed, [("Guest 1", Right::Comment), ("Guest 2", Right::Read)]);

        // Une v3 publiée ensuite ne change rien aux liens.
        let v3 = publish(&lib, &session, Some(&v2), "r3", "Rapport v3 confidentiel", b"png v3");

        // Lecteur simulé du commentateur : la v2 seulement.
        cx.update_window(window, |_, w, cx| {
            view.update(cx, |v, cx| {
                v.created = Some(("Guest 1".into(), commenter.clone()));
                v.open_reader(w, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        let reader = view.read_with(cx, |v, _| v.reader.clone().unwrap());
        let (number, texts) = reader.read_with(cx, |r, _| (r.page.as_ref().unwrap().number, r.texts.clone()));
        assert_eq!(number, 2);
        assert!(texts[0].1.content.starts_with("Rapport v2") && !texts[0].1.content.contains("v3") && !texts[0].1.content.contains(FOLDER));
        render(cx);

        // Un commentaire au clavier, puis le même renvoyé : un seul retour.
        let send = |cx: &mut gpui_kit::TestAppContext, body: &str| {
            let body = body.to_owned();
            cx.update_window(window, |_, w, cx| {
                reader.update(cx, |r, cx| {
                    r.draft.update(cx, |d, cx| d.set_value(body, w, cx));
                    r.submit(w, cx);
                })
            })
            .unwrap();
            cx.run_until_parked();
        };
        let reader_notice = |cx: &mut gpui_kit::TestAppContext| reader.read_with(cx, |r, _| r.notice.as_ref().map(|n| n.0.clone()));
        send(cx, "Préciser le chiffre du premier paragraphe.");
        assert_eq!(reader_notice(cx).as_deref(), Some("Comment sent on this version."));
        assert_eq!(reader.read_with(cx, |r, cx| r.draft.read(cx).value().to_string()), "");
        send(cx, "Préciser le chiffre du premier paragraphe.");
        assert_eq!(reader_notice(cx).as_deref(), Some("Already received. Nothing was added."));
        assert_eq!(reader.read_with(cx, |r, _| r.page.as_ref().unwrap().comments.len()), 1);

        // Révocation pendant la saisie : l'envoi est refusé, le brouillon reste à copier.
        cx.update_window(window, |_, w, cx| reader.update(cx, |r, cx| r.draft.update(cx, |d, cx| d.set_value("Second retour en cours", w, cx)))).unwrap();
        let id = shares.iter().find(|s| s.right == Right::Comment).unwrap().id.clone();
        view.update(cx, |v, cx| v.revoke(id, cx));
        cx.run_until_parked();
        send(cx, "Second retour en cours");
        assert_eq!(reader_notice(cx).as_deref(), Some("This link was revoked. Nothing new is accepted. Your draft is kept below: copy it before closing."));
        assert_eq!(reader.read_with(cx, |r, cx| r.draft.read(cx).value().to_string()), "Second retour en cours");
        assert!(reader.read_with(cx, |r, _| r.page.is_none() && r.texts.is_empty()));
        reader.update(cx, |r, cx| r.open_link(cx));
        cx.run_until_parked();
        assert!(reader.read_with(cx, |r, _| r.page.is_none()));
        render(cx);

        // Le propriétaire garde le retour admis, rattaché à la v2.
        let (comments, mut states) = view.read_with(cx, |v, _| (v.comments.clone(), v.shares.iter().map(|s| (s.right, s.state)).collect::<Vec<_>>()));
        states.sort_by_key(|(r, _)| *r == Right::Comment);
        assert_eq!(comments.iter().map(|c| (c.number, c.body.as_str())).collect::<Vec<_>>(), [(2, "Préciser le chiffre du premier paragraphe.")]);
        assert_eq!(states, [(Right::Read, State::Active), (Right::Comment, State::Revoked)]);
        assert!(store.comments(&*lib, session.who(), session.project(), &v3.id).unwrap().is_empty());
        assert!(lib.version(session.who(), session.project(), &v3.id).is_ok());

        // Après la révocation, une nouvelle cible est interdite tant que l'ancien brouillon existe.
        cx.update_window(window, |_, w, cx| {
            view.update(cx, |v, cx| {
                v.created = Some(("Guest 2".into(), reader_link.clone()));
                v.open_reader(w, cx);
            });
            assert!(reader.read(cx).page.is_none());
            assert!(reader.read(cx).has_draft(cx));
            reader.update(cx, |r, cx| r.discard(w, cx));
        }).unwrap();

        // Le lecteur : la v2 en lecture seule ; l'envoi au clavier est refusé, le brouillon reste.
        cx.update_window(window, |_, w, cx| {
            view.update(cx, |v, cx| {
                v.created = Some(("Guest 2".into(), reader_link.clone()));
                v.open_reader(w, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        let reader = view.read_with(cx, |v, _| v.reader.clone().unwrap());
        assert_eq!(reader.read_with(cx, |r, _| r.page.as_ref().map(|p| (p.number, p.right))), Some((2, Right::Read)));
        cx.update_window(window, |_, w, cx| {
            reader.update(cx, |r, cx| {
                r.draft.update(cx, |d, cx| d.set_value("Avis du lecteur", w, cx));
                r.submit(w, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        let refused = reader.read_with(cx, |r, _| r.notice.as_ref().map(|n| n.0.clone())).unwrap();
        assert!(refused.starts_with("This link is read-only."), "{refused}");
        assert_eq!(reader.read_with(cx, |r, cx| r.draft.read(cx).value().to_string()), "Avis du lecteur");
        // Un lien d'une autre forme (session, chemin) n'ouvre rien.
        cx.update_window(window, |_, w, cx| reader.update(cx, |r, cx| r.link_input.update(cx, |i, cx| i.set_value(format!("{FOLDER}/t-fictive"), w, cx)))).unwrap();
        reader.update(cx, |r, cx| r.open_link(cx));
        cx.run_until_parked();
        assert!(reader.read_with(cx, |r, _| r.page.is_none()));
        render(cx);

        // Rendu en français et textes traduits.
        with_language(Language::French, || render(cx));
        assert_eq!(with_language(Language::French, || Refusal::ReadOnly.to_string()), "Ce lien est en lecture seule. Les commentaires ne sont pas acceptés.");
        assert_eq!(with_language(Language::French, || duration_label(2)), "7 jours");
        // Aucune écriture hors du dossier jetable.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
