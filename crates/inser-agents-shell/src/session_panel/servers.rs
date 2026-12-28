//! US22 · T112 : les serveurs locaux de la session dans la fiche. Chaque ligne montre l'adresse
//! à ouvrir, l'écoute réelle, le processus et sa provenance ; le relevé est daté. Un clic relit
//! la machine avant d'ouvrir, un relevé refusé, ancien ou remis en cause n'ouvre rien. Une
//! adresse saisie à la main reste à part, marquée « manuelle ». Aucun arrêt n'est proposé ici :
//! seul le terminal d'inser qui détient un serveur peut l'arrêter, en se fermant.
//!
//! US23 : chaque serveur ouvrable propose aussi l'aperçu intégré. Le clic revérifie le serveur
//! comme pour le lien externe, puis ouvre l'onglet d'aperçu sur le lien vérifié
//! (`inser_agents::review::preview::open_verified`) ; rien ne s'ouvre sur un refus. Une adresse
//! manuelle n'est prévisualisée que si le relevé du clic l'attribue à la session ; non attribuée,
//! elle reste au seul navigateur externe, sur geste explicite. Sans moteur d'aperçu, la fiche le
//! dit et l'onglet propose l'ouverture externe identifiée, jamais automatique. Chaque relevé
//! signale aux aperçus vérifiés de la session un serveur disparu (image figée).

use gpui_kit::AppContext as _;
use gpui_kit::component::input::{InputEvent, InputState};
use inser_agents::review::preview::{PreviewTabs, open_session_server, preview_availability};
use inser_agents::review::terminals::servers::{
    LastSurveys, ManualCheck, ManualMatch, ManualUrl, ServerBoard, Survey, SurveyRequest, address_line, check_manual,
    check_server, doubt_line, link_label, manual_line, provenance_line, read_servers, unreadable_line,
};
use inser_agents::review::terminals::{TaskTerminals, TaskTerminalsEvent, TermView};
use inser_core::session_panel::servers::{Refusal, unverified_manual};

use super::*;

/// Où ouvrir une adresse revérifiée : le navigateur externe ou l'aperçu intégré (US23).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OpenIn {
    External,
    Preview,
}

/// Une adresse manuelle ne va à l'aperçu intégré que si le relevé du clic l'attribue à la session.
pub(super) fn manual_preview_offered(check: &ManualCheck) -> bool {
    matches!(check.matched, ManualMatch::Session { .. })
}

/// Pourquoi une adresse manuelle n'est pas prévisualisée.
fn not_attributed() -> &'static str {
    tr(
        "Not attributed to this session: the integrated preview only opens a verified server. Use the external browser.",
        "Non attribuée à cette session : l’aperçu intégré n’ouvre qu’un serveur vérifié. Utilise le navigateur externe.",
    )
}

/// La fiche quand le moteur d'aperçu manque : les liens restent au navigateur externe.
pub(super) fn preview_unavailable_line(cx: &App) -> Option<String> {
    preview_availability(cx).err().map(|reason| {
        tr_format!(
            "Integrated preview unavailable: {}. The preview tab offers the external browser instead.",
            "Aperçu intégré indisponible : {}. L’onglet d’aperçu propose le navigateur externe à la place.",
            reason.text()
        )
    })
}

/// Ce que la carte sait des serveurs de sa session.
pub(super) struct ServerCard {
    pub(super) board: ServerBoard,
    editing: bool,
    /// Le champ vient de s’ouvrir : la fiche défile jusqu’à lui, une fois.
    reveal: bool,
    editor: Option<(Entity<InputState>, Subscription)>,
    /// Valeur du champ et refus correspondant, effacés dès que la valeur change.
    refused: Option<(String, String)>,
    _terminals: Option<Subscription>,
}

impl ServerCard {
    pub(super) fn editing(&self) -> bool {
        self.editing
    }

    /// Le champ de l'adresse manuelle, s'il existe (tests).
    #[cfg(test)]
    pub(super) fn editor_input(&self) -> Option<Entity<InputState>> {
        self.editor.as_ref().map(|(input, _)| input.clone())
    }

    /// Reprend le dernier relevé de la session, daté et sans lien jusqu'à sa relecture. Une
    /// fermeture de terminal relit les serveurs (celui qu'il tenait disparaît).
    pub(super) fn new(task_id: &str, cx: &mut Context<SessionPanelView>) -> Self {
        let watch = cx.has_global::<CoreHandle>() && !SessionPanelView::demo(cx);
        let terminals = watch.then(|| {
            let terminals = TaskTerminals::global(cx);
            cx.subscribe(&terminals, |this, terminals, event: &TaskTerminalsEvent, cx| {
                let TaskTerminalsEvent::View { id } = event else { return };
                let ended = matches!(terminals.read(cx).views.get(id), None | Some(TermView::Exited { .. }));
                if ended && this.card.is_some() {
                    this.read_servers(cx).detach();
                }
            })
        });
        Self { board: ServerBoard::new(task_id, LastSurveys::last(cx, task_id)), editing: false, reveal: false, editor: None, refused: None, _terminals: terminals }
    }
}

impl SessionPanelView {
    /// Le bouton de l'aperçu reste attaché à son fil et à sa propre fenêtre.
    pub(super) fn show_preview_servers(&mut self, task: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.task(self.store.read(cx)) != Some(task) || !self.panel.read(cx).measured(task) {
            return;
        }
        if !self.panel.read(cx).visible(task) {
            self.panel.update(cx, |p, cx| p.toggle_for(task, cx));
        } else {
            window.focus(&self.focus, cx);
        }
        if let Some(card) = self.card.as_mut().filter(|c| c.task_id == task) {
            card.servers.reveal = true;
            self.read_servers(cx).detach();
            cx.notify();
        }
    }

    /// L'exemple a un CoreHandle, mais ses dossiers n'existent que dans le harness simulé.
    fn demo(cx: &App) -> bool {
        current_harness_client(cx).is_some_and(|client| client.mock().is_some())
    }

    /// Dossier de la session, projet et terminaux qu'inser détient pour elle.
    fn server_request(&self, cx: &mut Context<Self>) -> Option<SurveyRequest> {
        let card = self.card.as_ref()?;
        let task_id = card.task_id.clone();
        // Tant que le dossier de la session manque, le projet seul donnerait un
        // relevé « partagé » et figerait à tort un aperçu encore actif.
        let Load::Ready { value: folder } = &card.folder else { return None };
        let store = self.store.read(cx);
        if card.remote || card.waiting_for_folder || folder.trim().is_empty() || card.epoch != store.epoch
            || !store.session_connected(&task_id) || store.released_copy(&task_id).is_some()
        {
            return None;
        }
        let project = self.project(&task_id, cx);
        let owners = TaskTerminals::global(cx).read(cx).server_owners(&task_id);
        Some(SurveyRequest::for_session(&task_id, Some(folder), project.as_deref(), owners))
    }

    /// Relit les serveurs de la session ; la démonstration ne lit jamais la machine hôte.
    pub(super) fn read_servers(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let demo = Self::demo(cx);
        let readable = SERVER_DISCOVERY_SUPPORTED && cx.has_global::<CoreHandle>();
        let request = if !demo && readable { self.server_request(cx) } else { None };
        let Some(card) = self.card.as_mut() else { return Task::ready(()) };
        let task_id = card.task_id.clone();
        if demo {
            // La démonstration ne lit rien : aucun aperçu n'en est déduit.
            let generation = card.servers.board.begin_read();
            let empty = Survey { host: "local".into(), task_id, taken_at_ms: inser_agents::now_ms(), servers: vec![], doubtful: vec![], unreadable: 0 };
            card.servers.board.apply_read(generation, Ok(empty));
            cx.notify();
            return Task::ready(());
        }
        let Some(request) = request else { return Task::ready(()) };
        let opening = card.opening;
        let generation = card.servers.board.begin_read();
        let read = read_servers(cx, request.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                if this.card.as_ref().is_none_or(|c| c.opening != opening || c.task_id != task_id) {
                    return;
                }
                let current = this.server_request(cx);
                let Some(card) = this.card.as_mut() else { return };
                if current.as_ref() != Some(&request) {
                    if card.servers.board.apply_read(generation, Err(tr(
                        "The session changed. Refresh the panel.",
                        "La session a changé. Actualise le panneau.",
                    ).into())) {
                        cx.notify();
                    }
                    return;
                }
                // Ne jamais livrer une ancienne lecture au moteur avant la vérification
                // de la génération par la fiche.
                if !card.servers.board.apply_read(generation, result.clone()) {
                    return;
                }
                if let Ok(survey) = &result {
                    LastSurveys::remember(cx, survey);
                    // US23 : un aperçu vérifié dont le serveur a disparu se fige.
                    if let Some(previews) = PreviewTabs::try_global(cx) {
                        previews.update(cx, |p, cx| p.survey_seen(survey, cx));
                    }
                }
                cx.notify();
            });
        })
    }

    /// Relecture au clic : n'ouvre que le même processus de la session, à la même adresse, dans
    /// le navigateur externe ou l'aperçu intégré selon le bouton.
    fn open_server(&mut self, key: String, open_in: OpenIn, cx: &mut Context<Self>) {
        if !cx.has_global::<CoreHandle>() || Self::demo(cx) {
            return;
        }
        let Some(request) = self.server_request(cx) else { return };
        let Some(card) = self.card.as_mut() else { return };
        let Some((generation, target)) = card.servers.board.begin_check(&key) else { return };
        let task_id = card.task_id.clone();
        let opening = card.opening;
        let check = check_server(cx, request.clone(), target.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = check.await;
            let _ = this.update(cx, |this, cx| {
                let current = this.server_request(cx);
                let Some(card) = this.card.as_mut().filter(|c| c.opening == opening && c.task_id == task_id) else { return };
                let result = if current.as_ref() == Some(&request) { result } else { Err(Refusal::Replaced) };
                let refused = result.is_err();
                let link = result.as_ref().ok().cloned();
                match card.servers.board.apply_check(generation, result) {
                    Some(url) => match (open_in, link.filter(|l| l.url == url)) {
                        (OpenIn::External, _) => cx.open_url(&url),
                        (OpenIn::Preview, Some(link)) => {
                            open_session_server(cx, request, target, link);
                        }
                        (OpenIn::Preview, None) => {}
                    },
                    // Le relevé est remis en cause : il est relu aussitôt.
                    None if refused => this.read_servers(cx).detach(),
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn set_server_editing(&mut self, editing: bool, cx: &mut Context<Self>) {
        if let Some(card) = &mut self.card {
            card.servers.editing = editing;
            card.servers.reveal = editing;
            card.servers.refused = None;
            if !editing {
                card.servers.editor = None;
            }
            cx.notify();
        }
    }

    /// Le champ d'adresse a besoin de la fenêtre : il naît au rendu, avec le focus.
    pub(super) fn ensure_server_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = &mut self.card else { return };
        if !card.servers.editing || card.servers.editor.is_some() {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("http://localhost:3000"));
        input.update(cx, |i, cx| i.focus(window, cx));
        let events = cx.subscribe_in(&input, window, |this, input, e: &InputEvent, _, cx| match e {
            InputEvent::PressEnter { .. } => this.submit_manual(cx),
            InputEvent::Change => {
                if let Some(card) = &mut this.card
                    && let Some((previous, _)) = &card.servers.refused
                    && input.read(cx).value().as_str() != previous
                {
                    // Entrée peut produire une notification Change supplémentaire à texte égal.
                    card.servers.refused = None;
                    cx.notify();
                }
            }
            _ => {}
        });
        card.servers.editor = Some((input, events));
    }

    /// Une adresse saisie : refusée avec sa raison, sinon rapprochée d'un relevé (sans connexion).
    fn submit_manual(&mut self, cx: &mut Context<Self>) {
        let Some(card) = &mut self.card else { return };
        let Some((input, _)) = &card.servers.editor else { return };
        let text = input.read(cx).value().to_string();
        match card.servers.board.submit_manual(&text) {
            Err(refused) => {
                card.servers.refused = Some((text, refused));
                cx.notify();
            }
            Ok((generation, url)) => {
                card.servers.editing = false;
                card.servers.editor = None;
                card.servers.refused = None;
                self.check_manual_url(generation, url, None, cx);
            }
        }
    }

    /// Ouvre ensuite une adresse saisie et revérifiée : le navigateur externe quel que soit le
    /// rapprochement ; l'aperçu intégré seulement si le relevé l'attribue à la session.
    fn open_checked_manual(&mut self, open: Option<OpenIn>, check: &ManualCheck, cx: &mut Context<Self>) {
        match open {
            None => {}
            Some(OpenIn::External) => cx.open_url(&check.link.url),
            Some(OpenIn::Preview) if manual_preview_offered(check) => {
                if let (Some(target), Some(request)) = (check.target.clone(), self.server_request(cx)) {
                    open_session_server(cx, request, target, check.link.clone());
                }
            }
            Some(OpenIn::Preview) => {
                if let Some(card) = &mut self.card {
                    card.servers.board.message = Some((not_attributed().into(), true));
                }
            }
        }
    }

    /// Vérifie une adresse saisie ; `open` : l'ouvre ensuite ([`Self::open_checked_manual`]).
    fn check_manual_url(&mut self, generation: u64, url: ManualUrl, open: Option<OpenIn>, cx: &mut Context<Self>) {
        let readable = SERVER_DISCOVERY_SUPPORTED && cx.has_global::<CoreHandle>() && !Self::demo(cx);
        let request = if readable { self.server_request(cx) } else { None };
        let Some(card) = self.card.as_mut() else { return };
        let task_id = card.task_id.clone();
        let Some(request) = request else {
            let reason = if Self::demo(cx) {
                tr("this example does not read this computer", "cet exemple ne lit pas cet ordinateur").into()
            } else {
                tr("local servers can’t be read here", "les serveurs locaux ne sont pas lisibles ici").into()
            };
            let check = unverified_manual(&task_id, &url, reason, inser_agents::now_ms());
            if card.servers.board.apply_manual(generation, check.clone()) && cx.has_global::<CoreHandle>() {
                self.open_checked_manual(open, &check, cx);
            }
            cx.notify();
            return;
        };
        let opening = card.opening;
        let previous = card.servers.board.manual().and_then(|check| check.target.clone());
        let read = check_manual(cx, request.clone(), url.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let check = read.await;
            let _ = this.update(cx, |this, cx| {
                let current = this.server_request(cx);
                let Some(card) = this.card.as_mut().filter(|c| c.opening == opening && c.task_id == task_id) else { return };
                if current.as_ref() != Some(&request) {
                    let stale = unverified_manual(&task_id, &url, Refusal::Replaced.text(), inser_agents::now_ms());
                    card.servers.board.apply_manual(generation, stale);
                    cx.notify();
                    return;
                }
                if card.servers.board.apply_manual(generation, check.clone()) {
                    if open.is_some() && previous.is_some() && previous != check.target {
                        // Le texte peut contenir un chemin ou des paramètres pour l'ancien serveur.
                        // Montrer d'abord la nouvelle attribution, sans ouvrir l'adresse.
                        card.servers.board.message = Some((tr(
                            "The server changed. Check the address and the new server before opening.",
                            "Le serveur a changé. Vérifie l’adresse et le nouveau serveur avant d’ouvrir.",
                        ).into(), true));
                    } else {
                        this.open_checked_manual(open, &check, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Ouvre l'adresse saisie après l'avoir rapprochée d'un nouveau relevé.
    fn open_manual(&mut self, open_in: OpenIn, cx: &mut Context<Self>) {
        let Some(card) = &mut self.card else { return };
        let Some(text) = card.servers.board.manual().map(|m| m.link.url.clone()) else { return };
        if card.servers.board.manual_pending() {
            return;
        }
        if let Ok((generation, url)) = card.servers.board.submit_manual(&text) {
            self.check_manual_url(generation, url, Some(open_in), cx);
        }
    }

    fn server_note(index: &mut usize, text: impl Into<SharedString>, color: gpui_kit::Rgba, cx: &App) -> AnyElement {
        let text = text.into();
        *index += 1;
        div()
            .id(SharedString::from(format!("agents-sp-server-note-{index}")))
            .role(gpui_kit::Role::Label)
            .aria_label(text.clone())
            .px(px(6.0))
            .pb(px(4.0))
            .text_role(typography::CAPTION, cx)
            .text_color(color)
            .child(text)
            .into_any_element()
    }

    /// La section « Serveurs locaux » : relevé daté, serveurs attribués, écoutes douteuses,
    /// adresse manuelle. `local` : une session de cette machine.
    pub(super) fn servers(&mut self, local: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !local {
            return None;
        }
        let t = *cx.tokens();
        let now = inser_agents::now_ms();
        let me = cx.entity().downgrade();
        let reveal = self.card.as_mut().is_some_and(|c| std::mem::take(&mut c.servers.reveal));
        let card = self.card.as_ref()?;
        let board = &card.servers.board;
        let (rows_data, doubtful, unreadable, status, message) =
            (board.rows(now), board.doubtful().to_vec(), board.unreadable(), board.status(now), board.message.clone());
        let manual = board.manual().cloned();
        let pending = board.manual_pending();
        let (editing, editor, refused) = (card.servers.editing, card.servers.editor.as_ref().map(|(i, _)| i.clone()), card.servers.refused.as_ref().map(|(_, reason)| reason.clone()));
        let mut notes = 0usize;
        let mut rows = Vec::new();
        // Comme T3 Code : la section existe dès qu'un serveur est là, ou qu'une saisie est en cours.
        if rows_data.is_empty() && doubtful.is_empty() && manual.is_none() && !pending && !editing && message.is_none() {
            return None;
        }
        if reveal && !editing {
            rows.push(reveal_here());
        }
        let any_openable = rows_data.iter().any(|r| r.openable);
        let configure = if any_openable || manual.as_ref().is_some_and(manual_preview_offered) {
            inser_agents_ui::review::preview::configure_engine_button("agents-sp-server-configure-engine", &card.task_id, cx)
        } else {
            None
        };

        if let Some((text, alarm)) = status {
            rows.push(Self::server_note(&mut notes, text, if alarm { t.danger } else { t.fg_muted }, cx));
        }
        for (index, server) in rows_data.into_iter().enumerate() {
            let o = &server.observation;
            let label: SharedString = link_label(o).into();
            let tip: SharedString = tr_format!("Folder: {}", "Dossier : {}", o.root).into();
            let preview = server.openable.then(|| {
                let (me, key) = (me.clone(), server.key.clone());
                small(
                    SharedString::from(format!("agents-sp-server-preview-{index}")),
                    Lucide::Globe,
                    12.0,
                    tr_format!("Preview {label} in Inser after checking it again", "Prévisualiser {label} dans Inser après revérification").into(),
                    move |_, cx| {
                        me.update(cx, |this, cx| this.open_server(key.clone(), OpenIn::Preview, cx)).ok();
                    },
                    cx,
                )
            });
            let open = server.openable.then(|| {
                let (me, key) = (me.clone(), server.key.clone());
                small(
                    SharedString::from(format!("agents-sp-server-open-{index}")),
                    Lucide::ExternalLink,
                    12.0,
                    tr_format!(
                        "Open {label} in the external browser after checking it again",
                        "Ouvrir {label} dans le navigateur externe après revérification"
                    )
                    .into(),
                    move |_, cx| {
                        me.update(cx, |this, cx| this.open_server(key.clone(), OpenIn::External, cx)).ok();
                    },
                    cx,
                )
            });
            let copy = match (server.openable, o.url.clone()) {
                (true, Some(url)) => Some(self.copy_button(&format!("server-{index}"), url.clone(), tr_format!("Copy {url}", "Copier {url}"), cx)),
                _ => None,
            };
            rows.push(
                div()
                    .id(SharedString::from(format!("agents-sp-server-{index}")))
                    .role(gpui_kit::Role::Label)
                    .aria_label(label.clone())
                    .aria_description(tip.clone())
                    .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                    .flex()
                    .h(px(Control::LG.or((30.0, 6.0), cx).0))
                    .min_w_0()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(6.0))
                    // Vert : relevé actuel ; atténué : rien n'est présenté comme actif.
                    .child(div().size(px(6.0)).flex_none().rounded_full().bg(if server.openable { t.git_added } else { t.fg_muted }))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .font_family(inser_ui::appearance::FONT_MONO)
                            .text_size(typography::scaled(typography::size::XS, cx))
                            .text_color(if server.openable { t.fg_soft } else { t.fg_muted })
                            .child(label),
                    )
                    .child(muted(process_name(&o.name).to_string(), cx))
                    .children(preview)
                    .children(open)
                    .children(copy)
                    .into_any_element(),
            );
            rows.push(Self::server_note(&mut notes, provenance_line(o), t.fg_muted, cx));
            rows.push(Self::server_note(&mut notes, address_line(o), t.fg_muted, cx));
        }
        for d in &doubtful {
            rows.push(Self::server_note(&mut notes, doubt_line(d), t.diag_warning, cx));
        }
        if !doubtful.is_empty() {
            rows.push(Self::server_note(
                &mut notes,
                tr("Check the address yourself and enter it below.", "Vérifie l’adresse toi-même et saisis-la ci-dessous."),
                t.fg_muted,
                cx,
            ));
        }
        if let Some(text) = unreadable_line(unreadable) {
            rows.push(Self::server_note(&mut notes, text, t.fg_muted, cx));
        }
        if let Some((text, error)) = message {
            rows.push(Self::server_note(&mut notes, text, if error { t.danger } else { t.fg_muted }, cx));
        }
        // US23 : sans moteur, la fiche distingue le repli externe (rien ne s'ouvre de lui-même).
        let any_link = any_openable || manual.is_some();
        if any_link && let Some(text) = preview_unavailable_line(cx) {
            rows.push(
                div()
                    .id("agents-sp-server-preview-unavailable")
                    .role(gpui_kit::Role::Label)
                    .aria_label(SharedString::from(text.clone()))
                    .test_support()
                    .px(px(6.0))
                    .pb(px(4.0))
                    .text_role(typography::CAPTION, cx)
                    .text_color(t.diag_warning)
                    .child(text)
                    .into_any_element(),
            );
            if let Some(button) = configure {
                rows.push(div().flex().px(px(6.0)).pb(px(4.0)).child(button).into_any_element());
            }
        }

        if let Some(check) = &manual {
            let label: SharedString = check.link.url.clone().into();
            let (open_me, clear_me, preview_me) = (me.clone(), me.clone(), me.clone());
            let open = small(
                "agents-sp-server-manual-open".into(),
                Lucide::ExternalLink,
                12.0,
                tr_format!(
                    "Open {label} in the external browser (entered manually)",
                    "Ouvrir {label} dans le navigateur externe (saisie manuelle)"
                )
                .into(),
                move |_, cx| {
                    open_me.update(cx, |this, cx| this.open_manual(OpenIn::External, cx)).ok();
                },
                cx,
            );
            // Attribuée à la session par le dernier relevé : l'aperçu, revérifié au clic.
            let preview = manual_preview_offered(check).then(|| {
                small(
                    "agents-sp-server-manual-preview".into(),
                    Lucide::Globe,
                    12.0,
                    tr_format!("Preview {label} in Inser after checking it again", "Prévisualiser {label} dans Inser après revérification").into(),
                    move |_, cx| {
                        preview_me.update(cx, |this, cx| this.open_manual(OpenIn::Preview, cx)).ok();
                    },
                    cx,
                )
            });
            let clear = small(
                "agents-sp-server-manual-clear".into(),
                Lucide::X,
                12.0,
                tr("Remove this address", "Retirer cette adresse").into(),
                move |_, cx| {
                    clear_me
                        .update(cx, |this, cx| {
                            if let Some(card) = &mut this.card {
                                card.servers.board.clear_manual();
                                cx.notify();
                            }
                        })
                        .ok();
                },
                cx,
            );
            rows.push(row(
                "agents-sp-server-manual",
                Lucide::Globe,
                label,
                Some(div().flex().gap(px(2.0)).children(preview).child(open).child(clear).into_any_element()),
                None,
                None,
                cx,
            ));
            rows.push(Self::server_note(&mut notes, manual_line(check), t.fg_muted, cx));
        }
        if pending {
            rows.push(Self::server_note(&mut notes, tr("Checking the address…", "Vérification de l’adresse…"), t.fg_muted, cx));
        }
        if let (true, Some(input)) = (editing, editor) {
            let (submit, cancel) = (me.clone(), me.clone());
            if reveal {
                rows.push(reveal_here());
            }
            rows.push(
                div()
                    .id("agents-sp-server-manual-field")
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .px(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(28.0))
                            .flex()
                            .items_center()
                            .rounded(px(6.0))
                            .bg(t.fills().field)
                            .px(px(8.0))
                            .border_1()
                            .border_color(t.hairline)
                            .child(inser_ui::field::bare_input(&input, typography::INPUT.mono(), cx)),
                    )
                    .child(small(
                        "agents-sp-server-manual-submit".into(),
                        Lucide::Check,
                        13.0,
                        tr("Use this address", "Utiliser cette adresse").into(),
                        move |_, cx| {
                            submit.update(cx, |this, cx| this.submit_manual(cx)).ok();
                        },
                        cx,
                    ))
                    .child(small(
                        "agents-sp-server-manual-cancel".into(),
                        Lucide::X,
                        13.0,
                        tr("Cancel", "Annuler").into(),
                        move |_, cx| {
                            cancel.update(cx, |this, cx| this.set_server_editing(false, cx)).ok();
                        },
                        cx,
                    ))
                    .into_any_element(),
            );
            if let Some(refused) = refused {
                rows.push(Self::server_note(&mut notes, refused, t.danger, cx));
            }
        }
        Some(section(tr("Local servers", "Serveurs locaux"), rows, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::review::terminals::servers::{
        Doubt, Doubtful, LinkMode, ManualMatch, Observation, Ownership, ProcessIdentity, Protocol, Provenance,
    };
    use inser_core::i18n::{Language, with_language};

    fn observation(pid: u32, port: u16, address: &str, ownership: Ownership, provenance: Provenance) -> Observation {
        Observation {
            host: "local".into(),
            root: "/Users/dev/.orcharness/worktrees/desk-a".into(),
            process: ProcessIdentity { pid, started: 7 },
            name: "node".into(),
            address: address.into(),
            port,
            protocol: Protocol::Unknown,
            provenance,
            ownership,
            url: inser_core::session_panel::servers::link_for(address, port),
            observed_at_ms: inser_agents::now_ms(),
        }
    }

    /// Fixture rendable (démo, sans `Core` : la machine n'est jamais lue) : un relevé daté avec
    /// un serveur détenu par un terminal, un serveur observé par son parent, une écoute douteuse
    /// et un processus illisible ; puis le refus du système, et l'adresse saisie à la main.
    #[gpui_kit::test]
    fn la_fiche_date_invalide_et_garde_l_adresse_manuelle_a_part(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{
            HarnessClient,
            mock::{MockHarness, MockOptions},
            set_harness_client,
        };
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::{HarnessLink, View};
        use serde_json::json;

        let mock = MockHarness::new(MockOptions::instant());
        let (window, view) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            inser_agents_ui::init(cx);
            assert!(!cx.has_global::<CoreHandle>());
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.view = View::Sessions;
                s.panes = vec!["tache".into()];
                s.tasks.insert(
                    "tache".into(),
                    serde_json::from_value(json!({"taskId":"tache","repo":"/Users/dev/proj","engine":"codex","state":"idle"})).unwrap(),
                );
                s
            });
            AgentsStore::set_global(cx, store);
            SessionPanel::global(cx).update(cx, |p, cx| p.set_inline("tache", true, cx));
            gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| SessionPanelView::new(w, cx))).unwrap()
        });
        let render = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
            cx.run_until_parked();
        };
        render(cx);
        // AP-01 : pendant le retour à la fiche, Actualiser peut devancer task.created.
        // Une lecture des liens de PR ne doit pas abandonner celle du dossier.
        view.update(cx, |v, cx| {
            v.open_card("tache".into(), false, cx);
            v.refresh(cx);
        });
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            let folder = &v.card.as_ref().unwrap().folder;
            assert!(!matches!(folder, Load::Loading { .. }), "la réponse du dossier a été perdue");
            let folder = folder.clone();
            v.card.as_mut().unwrap().folder = Load::Loading { value: None };
            assert!(v.server_request(cx).is_none(), "le projet partagé ne suffit pas");
            v.card.as_mut().unwrap().folder = folder;
        });
        let now = inser_agents::now_ms();
        view.read_with(cx, |view, _| {
            let board = &view.card.as_ref().unwrap().servers.board;
            assert_eq!(board.status(now).map(|s| s.0), Some("No local server found for this session".into()));
        });

        // Un relevé synthétique, comme le donnerait la machine.
        view.update(cx, |view, cx| {
            let board = &mut view.card.as_mut().unwrap().servers.board;
            let read = board.begin_read();
            let survey = Survey {
                host: "local".into(),
                task_id: "tache".into(),
                taken_at_ms: inser_agents::now_ms(),
                servers: vec![
                    observation(11, 3000, "0.0.0.0", Ownership::Terminal { owner: 2 }, Provenance::OwnFolder),
                    observation(12, 5173, "::1", Ownership::Observed, Provenance::Ancestor { via: ProcessIdentity { pid: 10, started: 3 }, name: "zsh".into() }),
                ],
                doubtful: vec![Doubtful { port: 4000, address: "127.0.0.1".into(), doubt: Doubt::SharedPort }],
                unreadable: 1,
            };
            assert!(board.apply_read(read, Ok(survey)));
            cx.notify();
        });
        render(cx);
        let key = view.read_with(cx, |view, _| {
            let rows = view.card.as_ref().unwrap().servers.board.rows(inser_agents::now_ms());
            assert_eq!(rows.iter().map(|r| (r.observation.url.clone(), r.openable, r.stop)).collect::<Vec<_>>(), vec![
                (Some("http://127.0.0.1:3000".into()), true, Some(2)),
                (Some("http://[::1]:5173".into()), true, None),
            ]);
            rows[0].key.clone()
        });
        // Sans `Core`, un clic ne lit rien et n'ouvre rien : aucune vérification ne reste en cours.
        view.update(cx, |view, cx| view.open_server(key.clone(), OpenIn::External, cx));
        view.read_with(cx, |view, _| assert!(view.card.as_ref().unwrap().servers.board.rows(inser_agents::now_ms())[0].openable));

        // Refus du système : le relevé reste daté mais n'ouvre plus rien.
        view.update(cx, |view, cx| {
            let board = &mut view.card.as_mut().unwrap().servers.board;
            let read = board.begin_read();
            board.apply_read(read, Err("operation not permitted".into()));
            cx.notify();
        });
        render(cx);
        view.read_with(cx, |view, _| {
            let board = &view.card.as_ref().unwrap().servers.board;
            let now = inser_agents::now_ms();
            assert!(board.rows(now).iter().all(|r| !r.openable && r.stop.is_none()));
            assert_eq!(board.status(now), Some(("Last read just now · no longer current: operation not permitted".into(), true)));
        });

        // Saisie manuelle : refus en français, puis une adresse de boucle locale, non vérifiée ici.
        view.update(cx, |view, cx| view.set_server_editing(true, cx));
        render(cx);
        let input = view.read_with(cx, |view, _| view.card.as_ref().unwrap().servers.editor.as_ref().map(|(i, _)| i.clone()).expect("champ rendu"));
        let enter = |text: &'static str, cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window, |_, w, cx| input.update(cx, |i, cx| i.set_value(text, w, cx))).unwrap();
        };
        enter("http://192.168.1.2:3000", cx);
        with_language(Language::French, || view.update(cx, |view, cx| view.submit_manual(cx)));
        // GPUI peut annoncer une dernière fois la valeur identique après Entrée.
        cx.update_window(window, |_, _, cx| input.update(cx, |_, cx| cx.emit(InputEvent::Change))).unwrap();
        render(cx);
        view.read_with(cx, |view, _| {
            let card = &view.card.as_ref().unwrap().servers;
            assert_eq!(card.refused.as_ref().map(|(_, reason)| reason.as_str()), Some("Seul cet ordinateur est accepté : localhost, 127.0.0.1 ou [::1]"));
            assert!(card.editing && card.board.manual().is_none());
        });
        enter("http://localhost:5173/app", cx);
        cx.update_window(window, |_, _, cx| input.update(cx, |_, cx| cx.emit(InputEvent::Change))).unwrap();
        view.read_with(cx, |view, _| assert!(view.card.as_ref().unwrap().servers.refused.is_none()));
        view.update(cx, |view, cx| view.submit_manual(cx));
        render(cx);
        view.read_with(cx, |view, _| {
            let card = &view.card.as_ref().unwrap().servers;
            assert!(!card.editing && card.editor.is_none() && card.refused.is_none());
            let manual = card.board.manual().expect("adresse retenue");
            assert_eq!((manual.link.url.as_str(), manual.link.mode), ("http://localhost:5173/app", LinkMode::Manual));
            assert_eq!(manual.matched, ManualMatch::Unverified { reason: "this example does not read this computer".into() });
            // L'adresse manuelle ne devient pas une observation.
            assert_eq!(card.board.rows(inser_agents::now_ms()).len(), 2);
        });
        view.update(cx, |view, cx| {
            view.card.as_mut().unwrap().servers.board.clear_manual();
            cx.notify();
        });
        render(cx);
        view.read_with(cx, |view, _| assert!(view.card.as_ref().unwrap().servers.board.manual().is_none()));
    }

    /// US78 · T366 (AC-78.3) · fixture rendable (démo, sans `Core`, la machine n'est jamais lue) :
    /// le relevé lu par la fermeture du terminal propriétaire remplace le précédent. La ligne du
    /// serveur part, son ancienne clé n'ouvre plus rien, aucun arrêt ne reste proposé, l'adresse
    /// saisie reste à part et manuelle ; « Actualiser » et la saisie manuelle restent offertes,
    /// avec un identifiant et un rôle, en anglais puis en français. La relecture réelle à la
    /// fermeture est prouvée sur vrais processus dans `inser-core` (`us78_…`).
    #[gpui_kit::test]
    fn us78_la_fiche_relue_a_la_fermeture_du_terminal_garde_actualiser_et_saisie(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{
            HarnessClient,
            mock::{MockHarness, MockOptions},
            set_harness_client,
        };
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::{HarnessLink, View};
        use serde_json::json;

        let mock = MockHarness::new(MockOptions::instant());
        let (window, view) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            inser_agents_ui::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.view = View::Sessions;
                s.panes = vec!["tache".into()];
                s.tasks.insert(
                    "tache".into(),
                    serde_json::from_value(json!({"taskId":"tache","repo":"/Users/dev/proj","engine":"codex","state":"idle"})).unwrap(),
                );
                s
            });
            AgentsStore::set_global(cx, store);
            show_section(Section::Actions, cx);
            SessionPanel::global(cx).update(cx, |p, cx| p.set_inline("tache", true, cx));
            gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| SessionPanelView::new(w, cx))).unwrap()
        });
        let render = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
            cx.run_until_parked();
        };
        render(cx);
        let survey = |taken_at_ms: i64, servers: Vec<Observation>| Survey {
            host: "local".into(),
            task_id: "tache".into(),
            taken_at_ms,
            servers,
            doubtful: vec![],
            unreadable: 0,
        };
        // Le serveur de A, lancé depuis le terminal 2 de la session, et une adresse saisie.
        let before = inser_agents::now_ms() - 2_000;
        let key = view.update(cx, |view, cx| {
            let board = &mut view.card.as_mut().unwrap().servers.board;
            let read = board.begin_read();
            assert!(board.apply_read(read, Ok(survey(before, vec![observation(11, 3000, "127.0.0.1", Ownership::Terminal { owner: 2 }, Provenance::OwnFolder)]))));
            let (generation, url) = board.submit_manual("http://localhost:3000/").unwrap();
            assert!(board.apply_manual(generation, ManualCheck { matched: ManualMatch::NotObserved, ..unverified_manual("tache", &url, "—".into(), before) }));
            cx.notify();
            let rows = board.rows(inser_agents::now_ms());
            assert_eq!(rows.iter().map(|r| (r.openable, r.stop)).collect::<Vec<_>>(), vec![(true, Some(2))]);
            rows[0].key.clone()
        });
        render(cx);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("agents-sp-server-open-0").is_some());
        })
        .unwrap();

        // Le terminal 2 se ferme : la relecture (comme `ServerCard::new` la déclenche) ne voit
        // plus le serveur ; le relevé est daté de cette relecture.
        let after = inser_agents::now_ms();
        view.update(cx, |view, cx| {
            let board = &mut view.card.as_mut().unwrap().servers.board;
            let read = board.begin_read();
            assert!(board.apply_read(read, Ok(survey(after, vec![]))));
            cx.notify();
        });
        render(cx);
        view.read_with(cx, |view, _| {
            let board = &view.card.as_ref().unwrap().servers.board;
            let now = inser_agents::now_ms();
            assert!(board.rows(now).is_empty());
            assert!(board.status(now).is_some_and(|(text, alarm)| text == "No local server found for this session" && !alarm));
            let manual = board.manual().expect("l'adresse saisie reste");
            assert_eq!((manual.link.mode, manual.link.process), (LinkMode::Manual, None));
        });
        // L'ancienne clé ne donne plus aucune cible à revérifier.
        view.update(cx, |view, _| assert!(view.card.as_mut().unwrap().servers.board.begin_check(&key).is_none()));
        let role = |w: &mut Window, id: &'static str| w.find(id).role();
        let check = |cx: &mut gpui_kit::TestAppContext, refresh: &'static str, add: &'static str, status: &'static str, manual: &'static str| {
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert!(w.try_find("agents-sp-server-open-0").is_none() && w.try_find("agents-sp-server-preview-0").is_none());
                assert!(w.try_find("agents-sp-server-0").is_none());
                assert_eq!((w.find("agents-sp-refresh").label().map(str::to_string), role(w, "agents-sp-refresh")), (Some(refresh.into()), Some(gpui_kit::Role::Button)));
                assert_eq!((w.find("agents-sp-server-manual-add").label().map(str::to_string), role(w, "agents-sp-server-manual-add")), (Some(add.into()), Some(gpui_kit::Role::Button)));
                assert_eq!(role(w, "agents-sp-server-manual-open"), Some(gpui_kit::Role::Button));
                assert_eq!(role(w, "agents-sp-server-manual-clear"), Some(gpui_kit::Role::Button));
                assert!(w.try_find("agents-sp-server-manual-preview").is_none());
            })
            .unwrap();
            // Les notes d'état ne sont pas observables en test (pas de `test_support`) : leur texte
            // vient du tableau, dans la langue courante.
            view.read_with(cx, |view, _| {
                let board = &view.card.as_ref().unwrap().servers.board;
                assert_eq!(board.status(inser_agents::now_ms()), Some((status.to_string(), false)));
                assert_eq!(inser_agents::review::terminals::servers::manual_line(board.manual().unwrap()), manual);
            });
        };
        check(
            cx,
            "Refresh panel",
            "Enter a local address…",
            "No local server found for this session",
            "Entered manually · no server of this session was found there",
        );
        with_language(Language::French, || {
            check(
                cx,
                "Actualiser le panneau",
                "Saisir une adresse locale…",
                "Aucun serveur local trouvé pour cette session",
                "Saisie manuelle · aucun serveur de cette session n’y a été trouvé",
            )
        });
    }

    /// US23 : seule une adresse manuelle attribuée par le relevé va à l'aperçu intégré.
    #[test]
    fn us23_apercu_d_une_adresse_manuelle_seulement_si_attribuee() {
        let url = inser_core::session_panel::servers::parse_manual_url("http://localhost:5173/app").unwrap();
        let check = |matched| ManualCheck { matched, ..unverified_manual("tache", &url, "—".into(), 1) };
        assert!(manual_preview_offered(&check(ManualMatch::Session { process: ProcessIdentity { pid: 4, started: 1 }, name: "node".into() })));
        assert!(!manual_preview_offered(&check(ManualMatch::Doubtful { doubt: Doubt::SharedPort })));
        assert!(!manual_preview_offered(&check(ManualMatch::NotObserved)));
        assert!(!manual_preview_offered(&check(ManualMatch::Unverified { reason: "—".into() })));
    }

    /// US23 · fixture rendable (démo, sans `Core`, la machine n'est jamais lue) : chaque serveur
    /// ouvrable propose l'aperçu intégré à côté du lien externe, explicitement nommé ; sans moteur,
    /// la fiche le dit ; un clic sans relecture possible n'ouvre rien ; l'adresse manuelle non
    /// attribuée n'offre que le navigateur externe, attribuée elle offre aussi l'aperçu.
    #[gpui_kit::test]
    fn us23_la_fiche_propose_l_apercu_verifie_et_distingue_l_externe(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{
            HarnessClient,
            mock::{MockHarness, MockOptions},
            set_harness_client,
        };
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::review::tabs::{ReviewTab, ReviewTabs};
        use inser_agents::store::{HarnessLink, View};
        use serde_json::json;

        let mock = MockHarness::new(MockOptions::instant());
        let (window, view) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            inser_agents_ui::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.view = View::Sessions;
                s.panes = vec!["tache".into()];
                s.tasks.insert(
                    "tache".into(),
                    serde_json::from_value(json!({"taskId":"tache","repo":"/Users/dev/proj","engine":"codex","state":"idle"})).unwrap(),
                );
                s
            });
            AgentsStore::set_global(cx, store);
            inser_agents::review::preview::settings::install(cx, inser_agents::review::preview::settings::Source::Profile, vec![]);
            SessionPanel::global(cx).update(cx, |p, cx| p.set_inline("tache", true, cx));
            gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| SessionPanelView::new(w, cx))).unwrap()
        });
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            let board = &mut view.card.as_mut().unwrap().servers.board;
            let read = board.begin_read();
            let survey = Survey {
                host: "local".into(),
                task_id: "tache".into(),
                taken_at_ms: inser_agents::now_ms(),
                servers: vec![observation(11, 3000, "127.0.0.1", Ownership::Observed, Provenance::OwnFolder)],
                doubtful: vec![],
                unreadable: 0,
            };
            assert!(board.apply_read(read, Ok(survey)));
            cx.notify();
        });
        let label = |w: &mut Window, id: &'static str| w.find(id).label().map(str::to_string).unwrap_or_default();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let preview = label(w, "agents-sp-server-preview-0");
            assert!(preview.starts_with("Preview ") && preview.ends_with(" in Inser after checking it again"), "{preview}");
            let external = label(w, "agents-sp-server-open-0");
            assert!(external.ends_with(" in the external browser after checking it again"), "{external}");
            assert_eq!(label(w, "agents-sp-server-configure-engine"), "Configure engine…");
            assert_eq!(
                label(w, "agents-sp-server-preview-unavailable"),
                "Integrated preview unavailable: No preview engine is configured on this computer. The preview tab offers the external browser instead."
            );
        })
        .unwrap();
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert!(w.find("agents-sp-server-preview-0").label().unwrap().starts_with("Prévisualiser "));
                assert!(w.find("agents-sp-server-open-0").label().unwrap().contains(" dans le navigateur externe "));
                assert!(w.find("agents-sp-server-preview-unavailable").label().unwrap().starts_with("Aperçu intégré indisponible : "));
                assert_eq!(label(w, "agents-sp-server-configure-engine"), "Configurer le moteur…");
            })
            .unwrap();
        });

        // Sans `Core`, le clic ne relit rien : aucun onglet d'aperçu, aucune ouverture.
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click("agents-sp-server-preview-0", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(PreviewTabs::try_global(cx).is_none_or(|p| p.read(cx).tabs_of("tache").is_empty()));
            assert!(ReviewTabs::global(cx).read(cx).tabs("tache").open.iter().all(|t| !matches!(t, ReviewTab::Preview { .. })));
        });

        // Adresse manuelle non attribuée : seulement le navigateur externe ; attribuée : l'aperçu aussi.
        let put_manual = |matched: ManualMatch, cx: &mut gpui_kit::TestAppContext| {
            view.update(cx, |view, cx| {
                let board = &mut view.card.as_mut().unwrap().servers.board;
                let (generation, url) = board.submit_manual("http://localhost:5173/app").unwrap();
                let check = ManualCheck { matched, ..unverified_manual("tache", &url, "—".into(), inser_agents::now_ms()) };
                assert!(board.apply_manual(generation, check));
                cx.notify();
            });
        };
        put_manual(ManualMatch::NotObserved, cx);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("agents-sp-server-manual-open").is_some());
            assert!(w.try_find("agents-sp-server-manual-preview").is_none());
        })
        .unwrap();
        put_manual(ManualMatch::Session { process: ProcessIdentity { pid: 12, started: 7 }, name: "node".into() }, cx);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(label(w, "agents-sp-server-manual-preview"), "Preview http://localhost:5173/app in Inser after checking it again");
            assert_eq!(label(w, "agents-sp-server-manual-open"), "Open http://localhost:5173/app in the external browser (entered manually)");
        })
        .unwrap();

        view.update(cx, |view, cx| {
            let check = view.card.as_ref().unwrap().servers.board.manual().unwrap().clone();
            // SP-A01 : la fiche en colonne ne recouvre pas l'aperçu ; l'ouvrir ne la ferme pas.
            assert!(view.panel.read(cx).visible("tache"));
            view.open_checked_manual(Some(OpenIn::Preview), &check, cx);
            assert!(view.panel.read(cx).visible("tache"), "l'aperçu ne change pas le choix de la fiche");
        });
        cx.update_window(window, |_, w, cx| {
            use inser_agents::settings::pages::{NamedPage, SettingsPage};
            w.click("agents-sp-server-configure-engine", cx);
            let s = AgentsStore::global(cx);
            assert!(s.read(cx).view == View::Settings);
            assert_eq!(s.read(cx).settings_page, SettingsPage::Named(NamedPage::Engines));
        }).unwrap();
    }
}
