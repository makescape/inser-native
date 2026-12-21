//! US48 · T253 · Partager une version de la bibliothèque avec un invité, depuis la fiche de
//! version : aperçu exact de la projection expurgée, choix des pièces, du droit et de la durée,
//! remise du lien pour copie volontaire, suivi des retours et révocation immédiate.
//!
//! Aucun service de partage n'existe : les liens sont des liens de simulation, ouverts par le
//! [`GuestReaderView`] de ce poste. Ce lecteur ne reçoit que le dossier des partages et le lien :
//! ni session de bibliothèque, ni projet, ni fil, ni outil. Rien n'est écrit dans le
//! presse-papiers : l'utilisateur sélectionne et copie lui-même le lien affiché sur demande.
//! Toute E/S passe par l'exécuteur de fond.

use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use inser_agents::review::files::library::{LibrarySession, Tone, date_label};
use inser_core::harness::guest::{DURATIONS_MS, Endpoint, GuestLink, Refusal, Right, State};
use inser_core::store::guest::{Comment, CommentDraft, Grant, GuestPage, Posted, Preview, ShareStore, ShareSummary, Zone};
use inser_core::store::library::{Version, request_key};

use super::*;

/// Lignes d'un texte montrées dans l'aperçu et le lecteur.
const SHOWN_LINES: usize = 40;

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

fn text_box(id: String, title: String, text: &str, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    div()
        .id(SharedString::from(id))
        .role(gpui_kit::Role::Label)
        .aria_label(SharedString::from(title.clone()))
        .mx(px(6.0))
        .my(px(2.0))
        .p(px(6.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(t.hairline)
        .text_role(typography::CAPTION, cx)
        .text_color(t.fg_soft)
        .child(div().text_color(t.fg_muted).child(title))
        .children(text.lines().take(SHOWN_LINES).map(|l| div().child(l.to_owned())))
        .into_any_element()
}

fn frame(id: &'static str, children: Vec<AnyElement>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    div()
        .id(id)
        .flex()
        .flex_col()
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
    preview: Option<Preview>,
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
        op: impl FnOnce(&LibrarySession, &ShareStore) -> T + Send + 'static,
        done: impl FnOnce(&mut Self, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.notice = None;
        cx.notify();
        let (session, store) = (self.session.clone(), self.store.clone());
        let task = cx.background_executor().spawn(async move { op(&session, &store) });
        cx.spawn(async move |this, cx| {
            let out = task.await;
            let _ = this.update(cx, |v, cx| {
                v.busy = false;
                done(v, out);
                v.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Relit les partages et les retours de cette version, droits compris.
    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        let (session, store, version) = (self.session.clone(), self.store.clone(), self.version.id.clone());
        let task = cx.background_executor().spawn(async move {
            let lib = session.library().clone();
            let shares = store.shares(&*lib, session.who(), session.project(), Some(&version));
            let comments = store.comments(&*lib, session.who(), session.project(), &version);
            (shares, comments)
        });
        cx.spawn(async move |this, cx| {
            let (shares, comments) = task.await;
            let _ = this.update(cx, |v, cx| {
                match (shares, comments) {
                    (Ok(s), Ok(c)) => {
                        v.shares = s;
                        v.comments = c;
                    }
                    (Err(e), _) | (_, Err(e)) => {
                        // Un refus vide tout : rien de privé ne reste à l'écran.
                        v.shares.clear();
                        v.comments.clear();
                        v.preview = None;
                        v.notice = Some((e.to_string(), Tone::Danger));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_piece(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(p) = self.include.get_mut(i) {
            p.1 = !p.1;
            // Le choix a changé : l'aperçu doit être revu avant de partager.
            self.preview = None;
            cx.notify();
        }
    }

    pub(super) fn preview(&mut self, cx: &mut Context<Self>) {
        let include: Vec<String> = self.include.iter().filter(|p| p.1).map(|p| p.0.clone()).collect();
        if include.is_empty() {
            self.notice = Some((tr("Choose at least one piece to share.", "Choisis au moins une pièce à partager.").into(), Tone::Warning));
            cx.notify();
            return;
        }
        let (version, private) = (self.version.id.clone(), self.private.clone());
        self.run(
            move |s, store| store.prepare(&**s.library(), s.who(), s.project(), &version, &include, &private),
            |v, r| match r {
                Ok(p) => v.preview = Some(p),
                Err(e) => v.notice = Some((e.to_string(), Tone::Danger)),
            },
            cx,
        );
    }

    pub(super) fn create(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.preview.clone() else { return };
        let n = self.shares.len() + 1;
        let label = tr_format!("Guest {n}", "Invité {n}");
        let names: Vec<&str> = preview.pieces.iter().map(|p| p.name.as_str()).collect();
        let request = request_key(&[&self.nonce, right_code(self.right), &self.duration.to_string(), &label, &names.join("/")]);
        let grant = Grant { right: self.right, duration_ms: DURATIONS_MS[self.duration], label, endpoint: Endpoint::Simulation };
        self.run(
            move |s, store| store.create(&**s.library(), s.who(), &preview, &grant, &request),
            |v, r| match r {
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
        let id = share.clone();
        self.run(
            move |s, store| store.revoke(&**s.library(), s.who(), &id),
            move |v, r| match r {
                Ok(changed) => {
                    if v.created.as_ref().is_some_and(|(_, l)| l.share() == share) {
                        v.created = None;
                        v.shown_link = None;
                    }
                    v.notice = Some((
                        if changed {
                            tr("Link revoked. The guest’s next action is refused; feedback already received stays here.", "Lien révoqué. La prochaine action de l’invité est refusée ; les retours reçus restent ici.")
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
        let link = self.created.as_ref().map(|(_, l)| l.clone());
        let store = self.store.clone();
        let reader = cx.new(|cx| GuestReaderView::new(store, link.as_ref(), window, cx));
        if link.is_some() {
            reader.update(cx, |r, cx| r.open_link(cx));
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
                on(|v, _, cx| {
                    v.right = if v.right == Right::Read { Right::Comment } else { Right::Read };
                    cx.notify();
                })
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
                    cx.notify();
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
                .child(button("agents-sp-share-reader", tr("Simulated guest reader", "Lecteur invité simulé"), true, on(|v, w, cx| v.open_reader(w, cx)), cx))
                .into_any_element(),
        );

        if let Some(preview) = &self.preview {
            children.push(note(tr_format!("Guest view · v{} · {}", "Vue invitée · v{} · {}", preview.number, preview.title), t.fg_muted, cx));
            for (i, p) in preview.pieces.iter().enumerate() {
                match p.text() {
                    Some(text) => {
                        let count = p.redactions;
                        let title = tr_format!("{} · {count} passage(s) redacted", "{} · {count} passage(s) expurgé(s)", p.name);
                        children.push(text_box(format!("agents-sp-share-preview-{i}"), title, &text, cx));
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
                        true,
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
    link: Option<GuestLink>,
    page: Option<GuestPage>,
    texts: Vec<(String, String)>,
    zone: usize,
    draft: Entity<InputState>,
    notice: Option<(String, Tone)>,
    busy: bool,
    _subscriptions: [Subscription; 2],
}

impl GuestReaderView {
    pub(super) fn new(store: Arc<ShareStore>, link: Option<&GuestLink>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let url = link.map(GuestLink::url);
        let link_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder(tr("Paste a guest link", "Colle un lien invité"));
            if let Some(url) = url {
                s.set_value(url, window, cx);
            }
            s
        });
        let draft = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Your comment (Enter to send)", "Ton commentaire (Entrée pour envoyer)")));
        let subscriptions = [
            cx.subscribe_in(&link_input, window, |this, _, e: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { .. } = e {
                    this.open_link(cx);
                }
            }),
            cx.subscribe_in(&draft, window, |this, _, e: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = e {
                    this.submit(window, cx);
                }
            }),
        ];
        Self { store, link_input, link: None, page: None, texts: vec![], zone: 0, draft, notice: None, busy: false, _subscriptions: subscriptions }
    }

    /// Un refus de lecture retire tout contenu partagé de l'écran ; le brouillon reste.
    fn refused(&mut self, r: Refusal, typing: bool) {
        if matches!(r, Refusal::Revoked | Refusal::Expired | Refusal::NotFound | Refusal::Unavailable) {
            self.page = None;
            self.texts.clear();
        }
        let mut text = r.to_string();
        if typing {
            text.push(' ');
            text.push_str(tr("Your draft is kept below: copy it before closing.", "Ton brouillon reste ci-dessous : copie-le avant de fermer."));
        }
        self.notice = Some((text, Tone::Danger));
    }

    /// Ouvre le lien saisi : la page puis chaque texte partagé, chacun contrôlé.
    pub(super) fn open_link(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let link = match GuestLink::parse(self.link_input.read(cx).value().as_ref()) {
            Ok(l) => l,
            Err(r) => {
                self.link = None;
                self.refused(r, false);
                cx.notify();
                return;
            }
        };
        self.link = Some(link.clone());
        self.busy = true;
        self.notice = None;
        let store = self.store.clone();
        let task = cx.background_executor().spawn(async move {
            let page = store.open(&link)?;
            let mut texts = vec![];
            for p in page.pieces.iter().filter(|p| texty(&p.name, &p.media)) {
                let bytes = store.read(&link, &p.name)?;
                texts.push((p.name.clone(), String::from_utf8_lossy(&bytes).into_owned()));
            }
            Ok::<_, Refusal>((page, texts))
        });
        cx.spawn(async move |this, cx| {
            let opened = task.await;
            let _ = this.update(cx, |v, cx| {
                v.busy = false;
                match opened {
                    Ok((page, texts)) => {
                        v.zone = v.zone.min(page.pieces.len().saturating_sub(1));
                        v.page = Some(page);
                        v.texts = texts;
                    }
                    Err(r) => v.refused(r, false),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Envoie le brouillon sur la zone choisie. La même saisie rejouée n'ajoute rien ; un refus
    /// (lecture seule, révocation, échéance) laisse le brouillon dans son champ.
    pub(super) fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(link), Some(page)) = (self.link.clone(), &self.page) else { return };
        let body = self.draft.read(cx).value().to_string();
        if body.trim().is_empty() || self.busy {
            return;
        }
        let Some(piece) = page.pieces.get(self.zone).map(|p| p.name.clone()) else { return };
        let request = request_key(&[link.share(), &piece, body.trim()]);
        let draft = CommentDraft { zone: Zone { piece, lines: None }, body, request };
        self.busy = true;
        self.notice = None;
        cx.notify();
        let store = self.store.clone();
        let task = cx.background_executor().spawn(async move {
            let posted: Result<Posted, Refusal> = store.comment(&link, &draft);
            let page = posted.is_ok().then(|| store.open(&link));
            (posted, page)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (posted, page) = task.await;
            let _ = this.update_in(cx, |v, window, cx| {
                v.busy = false;
                match posted {
                    Ok(p) => {
                        v.draft.update(cx, |d, cx| d.set_value("", window, cx));
                        v.notice = Some((
                            if p.deduplicated {
                                tr("Already received. Nothing was added.", "Déjà reçu. Rien n’a été ajouté.")
                            } else {
                                tr("Comment sent on this version.", "Commentaire envoyé sur cette version.")
                            }
                            .into(),
                            Tone::Success,
                        ));
                        match page {
                            Some(Ok(page)) => v.page = Some(page),
                            Some(Err(r)) => v.refused(r, false),
                            None => {}
                        }
                    }
                    Err(r) => v.refused(r, true),
                }
                cx.notify();
            });
        })
        .detach();
    }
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
        let mut children: Vec<AnyElement> = vec![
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
        ];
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
                    Some((_, text)) => children.push(text_box(format!("agents-guest-piece-{i}"), p.name.clone(), text, cx)),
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
        if self.link.is_some() {
            children.push(field("agents-guest-draft", tr("Comment", "Commentaire"), &self.draft, window, cx));
            let can_send = !self.busy && self.page.as_ref().is_some_and(|p| p.right == Right::Comment);
            children.push(
                div()
                    .flex()
                    .mx(px(6.0))
                    .my(px(2.0))
                    .child(button("agents-guest-send", tr("Send", "Envoyer"), can_send, on(|v, w, cx| v.submit(w, cx)), cx))
                    .into_any_element(),
            );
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
        assert!(texts[0].1.starts_with("Rapport v2") && !texts[0].1.contains("v3") && !texts[0].1.contains(FOLDER), "{texts:?}");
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
