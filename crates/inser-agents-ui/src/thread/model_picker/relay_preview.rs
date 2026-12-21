//! Aperçu d'un relais entre moteurs ou comptes (US04, T020) : source, destination (compte
//! masqué), dossier, mode, contenu préparé par Inser, messages concernés dans leur ordre et
//! omissions, dont « Mémoire du moteur inconnue ». Trois issues : annuler (aucun relais),
//! confirmer le relais, ou démarrer un nouveau fil avec un résumé relu et borné.
//!
//! La vue garde l'aperçu lu ([`RelayPreview`]) et le compare à celui du store à chaque
//! changement : s'il diffère, la confirmation est désactivée jusqu'à « Relire l'aperçu ». Le store
//! refuse de toute façon une empreinte dépassée (`confirm_relay_preview`, `start_relay_thread`).
//!
//! Pendant un tour, le fil change sans cesse : l'aperçu reste invalidé (aucune garde relâchée),
//! mais la vue dit que l'agent travaille, même sur un aperçu frais, et relit l'aperçu d'elle-même
//! à chaque fin de tour : « Confirmer » devient possible sans rouvrir (AC-51.2).
//!
//! Un changement manuel confirmable met la file en pause dès l'ouverture : « Annuler » lève celle
//! que cette vue a posée ; la vue disparue autrement, elle reste, montrée par le plateau.

use std::rc::Rc;

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use inser_agents::compose::queue::{Hold, QueueState};
use inser_agents::harness::TaskState;
use inser_agents::store::{AgentsStore, HarnessLink, MessageFate, Omission, RelayDecision, RelayKind, RelayPreview, RelayRefusal};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::{focus_ring, focus_ring_on_fill};
use inser_ui::typography;

use crate::theme::{ThreadTheme, ThreadTypography as _, alpha};

/// Les textes d'un aperçu, dans la langue courante. Pur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewLines {
    pub title: String,
    pub limit: Option<String>,
    pub from: String,
    pub to: String,
    pub folder: String,
    pub mode: String,
    pub prepared: Option<String>,
    pub queue: Vec<String>,
    pub omissions: Vec<String>,
    pub blocked: Option<String>,
    /// Le bouton de confirmation ; `None` : non offert (protocoles absents, choix manuel sous
    /// Bash), `blocked` dit pourquoi.
    pub confirm: Option<String>,
}

pub fn preview_lines(p: &RelayPreview) -> PreviewLines {
    preview_lines_with_pause(p, false)
}

// Une proposition de quota peut succéder à un choix manuel dans le même aperçu.
fn preview_lines_with_pause(p: &RelayPreview, preview_pause: bool) -> PreviewLines {
    let title = match p.kind {
        RelayKind::Quota => tr("Preview the relay", "Aperçu du relais"),
        RelayKind::Manual => tr("Preview the engine change", "Aperçu du changement de moteur"),
    };
    let mode = p.mode.map_or_else(|| tr("Session default", "Celui de la session").to_string(), |m| m.label().to_string());
    let prepared = p.prepared.as_ref().map(|c| {
        let what = if c.resend { tr("resend of the refused message", "renvoi du message refusé") } else { tr("request to continue", "demande de poursuite") };
        tr_format!(
            "Prepared by Inser ({what}): “{}” · attachments: {}",
            "Préparé par Inser ({what}) : « {} » · pièces jointes : {}",
            c.text,
            c.attachments
        )
    });
    let conditional = p.kind == RelayKind::Manual || preview_pause;
    let queue = p
        .queue
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let files = if m.attachments > 0 { tr_format!(" · attachments: {}", " · pièces jointes : {}", m.attachments) } else { String::new() };
            let fate = match m.fate {
                MessageFate::Paused if conditional && !p.offered => tr("Paused", "En pause"),
                MessageFate::Paused if conditional => tr("Queued", "En file"),
                fate => fate.text(),
            };
            format!("{}. {}{files} — {fate}", i + 1, m.excerpt)
        })
        .collect();
    PreviewLines {
        title: title.into(),
        limit: p.limit.clone(),
        from: tr_format!("From: {}", "Depuis : {}", p.from.label()),
        to: tr_format!("To: {}", "Vers : {}", p.to.label()),
        folder: tr_format!("Folder: {}", "Dossier : {}", p.folder),
        mode: tr_format!("Mode: {mode}", "Mode : {mode}"),
        prepared,
        queue,
        omissions: p.omissions.iter().map(|o| match o {
            Omission::QueuedNotSent(n) if conditional && !p.offered => tr_format!("Queued messages: {n}.", "Messages en file : {n}."),
            Omission::QueuedNotSent(n) if conditional => tr_format!(
                "If you confirm, queued messages ({n}) stay paused until you choose “Resume”.",
                "Si tu confirmes, les messages en file ({n}) restent en pause jusqu’à « Reprendre »."
            ),
            _ => o.text(),
        }).collect(),
        blocked: p.blocked.clone(),
        confirm: p.offered.then(|| tr_format!("Continue on {}", "Continuer sur {}", p.to.label())),
    }
}

/// Le compteur du résumé : « 120 / 8192 bytes ».
pub fn summary_count(bytes: usize, max: usize) -> String {
    tr_format!("{bytes} / {max} bytes", "{bytes} / {max} octets")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Preview,
    NewThread,
}

type OnClose = Rc<dyn Fn(&mut Window, &mut App)>;

/// L'aperçu du relais de `task_id`, avec ses actions.
pub struct RelayPreviewView {
    task_id: String,
    /// L'aperçu lu par l'utilisateur (`None` : plus rien à relayer).
    shown: Option<RelayPreview>,
    /// Le store a changé depuis la lecture.
    stale: bool,
    /// Un tour de la tâche est en cours (démarrage ou exécution).
    working: bool,
    /// L'aperçu vient d'être relu seul à la fin d'un tour.
    followed_turn: bool,
    /// La marque de la pause que cette vue a posée sur la file de sa session.
    pause: Option<u64>,
    page: Page,
    summary: Entity<TextareaState>,
    scroll: gpui_kit::ScrollHandle,
    reading: gpui_kit::FocusHandle,
    action_focused: bool,
    notice: Option<SharedString>,
    on_close: OnClose,
    _subscriptions: Vec<Subscription>,
}

impl RelayPreviewView {
    pub fn new(task_id: impl Into<String>, on_close: impl Fn(&mut Window, &mut App) + 'static, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let task_id = task_id.into();
        let store = AgentsStore::global(cx);
        // La pause avant la lecture : l'écran lu décrit une file qui ne part plus seule.
        let pause = store.update(cx, |s, cx| s.pause_for_relay_preview(&task_id, cx));
        let shown = store.read(cx).relay_preview(&task_id);
        let summary = cx.new(|cx| {
            let mut s = TextareaState::new(window, cx).auto_grow(4, 12);
            s.set_value(shown.as_ref().map(|p| p.summary.text.clone()).unwrap_or_default(), window, cx);
            s
        });
        let subscriptions = vec![
            cx.observe(&store, |this, store, cx| {
                let working = task_working(store.read(cx), &this.task_id);
                let ended = this.working && !working;
                if working != this.working {
                    this.working = working;
                    cx.notify();
                }
                let current = store.read(cx).relay_preview(&this.task_id).map(|p| p.fingerprint);
                let stale = current != this.shown.as_ref().map(|p| p.fingerprint);
                if ended {
                    // Le tour est fini : la nouvelle version s'affiche ; la confirmation porte sur elle.
                    this.reread(cx);
                    this.followed_turn = true;
                } else if stale != this.stale {
                    this.stale = stale;
                    this.scroll.set_offset(Default::default());
                    cx.notify();
                }
            }),
            cx.subscribe(&summary, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        let working = task_working(store.read(cx), &task_id);
        Self {
            task_id, shown, stale: false, working, followed_turn: false, pause, page: Page::Preview, summary,
            scroll: Default::default(), reading: cx.focus_handle().tab_stop(true), action_focused: false, notice: None,
            on_close: Rc::new(on_close), _subscriptions: subscriptions,
        }
    }

    pub(crate) fn focus_reading(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.reading, cx);
    }

    fn scroll_reading(&self, event: &gpui_kit::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.reading.is_focused(window) {
            return;
        }
        let mut offset = self.scroll.offset();
        let page = self.scroll.bounds().size.height;
        offset.y += match event.keystroke.key.as_str() {
            "up" => px(20.),
            "down" => -px(20.),
            "pageup" => page,
            "pagedown" => -page,
            _ => return,
        };
        self.scroll.set_offset(offset);
        cx.stop_propagation();
        cx.notify();
    }

    /// L'annulation agit sur la file actuelle, même quand l'aperçu reste à relire.
    fn cancel_pause_text(&self, cx: &App) -> Option<&'static str> {
        let store = AgentsStore::try_global(cx)?;
        let store = store.read(cx);
        let queue = store.queues.get(&self.task_id)?;
        let mark = queue.relay_pause?;
        if !queue.items.iter().any(|m| m.state == QueueState::Waiting) {
            return None;
        }
        if self.pause != Some(mark) {
            return Some(tr("“Cancel” leaves the queue paused.", "« Annuler » ne lève pas la pause de la file."));
        }
        // Une priorité peut passer devant l’arrêt, même si un autre envoi est incertain.
        // Dans ces cas, la date d’ajout ne suffit pas à décrire le sort des messages.
        if queue.urgent.is_some() || queue.stop_on_admission.is_some() {
            return Some(tr(
                "“Cancel” lifts only this preview’s pause. Some messages may be sent without “Resume”.",
                "« Annuler » ne lève que la pause de cet aperçu. Certains messages peuvent partir sans « Reprendre ».",
            ));
        }
        // L’arrêt ne retient que les messages déjà présents (voir next_step).
        let added_since_stop = queue.items.iter().any(|m| m.state == QueueState::Waiting && m.after_stop);
        // Une admission retrouvée relance la file, mais ne lève ni un échec ni une absence établie.
        let absent = queue.items.iter().any(|m| m.state == QueueState::Absent);
        if absent || queue.items.iter().any(|m| m.state == QueueState::Uncertain) {
            return Some(match queue.hold {
                None if !absent => tr(
                    "“Cancel” lifts only this preview’s pause. If the log confirms the message was received, queued messages may be sent without “Resume”. Check the queue.",
                    "« Annuler » ne lève que la pause de cet aperçu. Si le journal confirme la réception du message, les messages en attente peuvent partir sans « Reprendre ». Vérifie la file.",
                ),
                Some(Hold::Stopped) if !absent && added_since_stop => tr(
                    "“Cancel” lifts only this preview’s pause. If the log confirms receipt, only messages added since the stop may be sent without “Resume”. Check the queue.",
                    "« Annuler » ne lève que la pause de cet aperçu. Si le journal confirme la réception, seuls les messages ajoutés depuis l’arrêt peuvent partir sans « Reprendre ». Vérifie la file.",
                ),
                _ => tr(
                    "“Cancel” lifts only this preview’s pause. Check the queue before resuming.",
                    "« Annuler » ne lève que la pause de cet aperçu. Vérifie la file avant de reprendre.",
                ),
            });
        }
        let offline = !store.connected || store.link != HarnessLink::Ready;
        Some(match queue.hold {
            Some(Hold::Failed) => tr(
                "“Cancel” lifts only this preview’s pause. The queue stays paused after the failure.",
                "« Annuler » ne lève que la pause de cet aperçu. La file reste suspendue après l’échec.",
            ),
            Some(Hold::Stopped) if !added_since_stop => tr(
                "“Cancel” lifts only this preview’s pause. Messages queued before the stop stay paused.",
                "« Annuler » ne lève que la pause de cet aperçu. Les messages en file avant l’arrêt restent en pause.",
            ),
            Some(Hold::Stopped) if offline => tr(
                "“Cancel” lifts only this preview’s pause. After reconnection, messages added since the stop may be sent without “Resume”. Earlier messages stay paused.",
                "« Annuler » ne lève que la pause de cet aperçu. Après reconnexion, les messages ajoutés depuis l’arrêt peuvent partir sans « Reprendre ». Les précédents restent en pause.",
            ),
            Some(Hold::Stopped) => tr(
                "“Cancel” lifts only this preview’s pause. Messages added since the stop may be sent without “Resume”. Earlier messages stay paused.",
                "« Annuler » ne lève que la pause de cet aperçu. Les messages ajoutés depuis l’arrêt peuvent partir sans « Reprendre ». Les précédents restent en pause.",
            ),
            None if offline => tr(
                "“Cancel” lifts only this preview’s pause. Queued messages may be sent after reconnection.",
                "« Annuler » ne lève que la pause de cet aperçu. Les messages en file peuvent partir après reconnexion.",
            ),
            None => tr(
                "“Cancel” lifts only the pause set by this preview. Queued messages may then be sent.",
                "« Annuler » ne lève que la pause de cet aperçu. Les messages en file peuvent alors partir.",
            ),
        })
    }

    /// « Annuler » : la pause posée par cette vue est levée, puis la vue se ferme.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mark) = self.pause.take() {
            let task = self.task_id.clone();
            AgentsStore::global(cx).update(cx, |s, cx| s.lift_preview_pause(&task, mark, cx));
        }
        (self.on_close)(window, cx);
    }

    /// L'aperçu affiché.
    pub fn shown(&self) -> Option<&RelayPreview> {
        self.shown.as_ref()
    }

    pub fn is_stale(&self) -> bool {
        self.stale
    }

    /// « Relire l'aperçu » : la nouvelle version remplace l'ancienne ; le résumé modifié reste.
    fn reread(&mut self, cx: &mut Context<Self>) {
        self.shown = AgentsStore::global(cx).read(cx).relay_preview(&self.task_id);
        self.stale = false;
        self.scroll.set_offset(Default::default());
        self.notice = None;
        self.followed_turn = false;
        cx.notify();
    }

    fn replace(&mut self, preview: Option<RelayPreview>, cx: &mut Context<Self>) {
        self.shown = preview;
        self.stale = false;
        self.scroll.set_offset(Default::default());
        self.notice = Some(inser_agents::store::relay_stale_text().into());
        self.followed_turn = false;
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fingerprint) = self.shown.as_ref().map(|p| p.fingerprint).filter(|_| !self.stale) else { return };
        let task = self.task_id.clone();
        let decision = AgentsStore::global(cx).update(cx, |s, cx| s.confirm_relay_preview(&task, fingerprint, cx));
        match decision {
            RelayDecision::Queued => (self.on_close)(window, cx),
            RelayDecision::Stale(preview) => self.replace(preview.map(|p| *p), cx),
            RelayDecision::Refused => {
                let reason = self.shown.as_ref().and_then(|p| p.blocked.clone());
                self.notice = Some(reason.unwrap_or_else(|| tr("This confirmation was declined.", "Cette confirmation a été refusée.").into()).into());
                cx.notify();
            }
        }
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fingerprint) = self.shown.as_ref().map(|p| p.fingerprint).filter(|_| !self.stale) else { return };
        let (task, text) = (self.task_id.clone(), self.summary.read(cx).value().to_string());
        let started = AgentsStore::global(cx).update(cx, |s, cx| s.start_relay_thread(&task, fingerprint, &text, cx));
        match started {
            Ok(start) => {
                start.detach();
                (self.on_close)(window, cx);
            }
            Err(RelayRefusal::Stale(preview)) => self.replace(preview.map(|p| *p), cx),
            Err(refusal) => {
                self.notice = Some(refusal.text().into());
                cx.notify();
            }
        }
    }

    fn show_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        self.scroll.set_offset(Default::default());
        self.notice = None;
        self.followed_turn = false;
        cx.notify();
    }
}

fn task_working(store: &AgentsStore, task_id: &str) -> bool {
    store.tasks.get(task_id).is_some_and(|t| matches!(t.state, TaskState::Starting | TaskState::Running))
}

fn action(id: &'static str, label: impl Into<SharedString>, primary: bool, disabled: bool, th: ThreadTheme) -> Button {
    let label = label.into();
    Button::new(id)
        .accessibility_label(label.clone())
        .disabled(disabled)
        .map(|b| if primary { b.min_w_0() } else { b.flex_none() })
        .h(th.rem(1.75))
        .px(px(10.0))
        .rounded(px(7.0))
        .th_role(typography::BUTTON_SM, &th)
        .text_color(if primary { th.primary_fg } else { th.muted_fg })
        .when(primary, |b| b.bg(th.primary))
        .when(disabled, |b| b.opacity(0.5))
        .when(!disabled, |b| b.cursor_pointer())
        .focus_visible(move |s| s.shadow(if primary { focus_ring_on_fill(th.ring, th.primary_fg) } else { vec![focus_ring(th.ring)] }))
        .hover(move |s| if primary { s.bg(alpha(th.primary, 0.9)) } else { s.bg(th.accent).text_color(th.foreground) })
        .child(div().min_w_0().truncate().child(label))
}

/// Une ligne lisible et nommée pour les lecteurs d'écran.
fn line(id: impl Into<gpui_kit::ElementId>, text: impl Into<SharedString>, color: gpui_kit::Rgba) -> AnyElement {
    let text: SharedString = text.into();
    div().id(id).role(Role::Label).aria_label(text.clone()).min_w_0().text_color(color).child(text).test_support().into_any_element()
}

fn section(title: &'static str, th: &ThreadTheme) -> AnyElement {
    div().mt(px(6.0)).th_role(typography::CAPTION, th).text_color(th.muted_fg).child(title).into_any_element()
}

impl Render for RelayPreviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let blocked = self.stale || self.shown.as_ref().is_none_or(|p| p.blocked.is_some());
        let cancel_pause = self.cancel_pause_text(cx).map(|text| line("relay-preview-cancel-pause", text, th.warning_fg));
        let body: AnyElement = match (&self.shown, self.page) {
            (None, _) => div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(line("relay-preview-gone", tr("No relay to confirm.", "Aucun relais à confirmer."), th.muted_fg))
                .children(cancel_pause)
                .into_any_element(),
            (Some(p), Page::Preview) => {
                let l = preview_lines_with_pause(p, cancel_pause.is_some());
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .when_some(l.limit, |d, limit| d.child(line("relay-preview-limit", limit, th.warning_fg)))
                    .child(line("relay-preview-from", l.from, th.foreground))
                    .child(line("relay-preview-to", l.to, th.foreground))
                    .child(line("relay-preview-folder", l.folder, th.muted_fg))
                    .child(line("relay-preview-mode", l.mode, th.muted_fg))
                    .when_some(l.prepared, |d, prepared| d.child(line("relay-preview-prepared", prepared, th.foreground)))
                    .when(!l.queue.is_empty(), |d| {
                        d.child(section(tr("Messages concerned, in order", "Messages concernés, dans l’ordre"), &th)).children(
                            l.queue.into_iter().enumerate().map(|(i, q)| line(SharedString::from(format!("relay-preview-queue-{i}")), q, th.foreground)),
                        )
                    })
                    .children(cancel_pause)
                    .child(section(tr("Left out or unknown", "Omis ou inconnu"), &th))
                    .children(
                        l.omissions
                            .into_iter()
                            .enumerate()
                            .map(|(i, o)| line(SharedString::from(format!("relay-preview-omission-{i}")), o, th.warning_fg)),
                    )
                    .when_some(l.blocked, |d, reason| d.child(line("relay-preview-blocked", reason, th.destructive)))
                    .into_any_element()
            }
            (Some(p), Page::NewThread) => {
                let bytes = self.summary.read(cx).value().len();
                let over = bytes > p.summary.max_bytes;
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(line("relay-summary-dest", tr_format!("Starts on: {}", "Démarre sur : {}", p.to.label()), th.foreground))
                    .child(line(
                        "relay-summary-scope",
                        tr(
                            "The new thread receives only this text. Review and edit it before starting.",
                            "Le nouveau fil ne reçoit que ce texte. Relis-le et modifie-le avant de démarrer.",
                        ),
                        th.muted_fg,
                    ))
                    .child(
                        div()
                            .id("relay-summary-field")
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(if over { th.destructive } else { th.border })
                            .px(px(8.0))
                            .py(px(4.0))
                            .child(Textarea::new(&self.summary).appearance(false).aria_label(tr("Summary for the new thread", "Résumé du nouveau fil"))),
                    )
                    .child(line("relay-summary-count", summary_count(bytes, p.summary.max_bytes), if over { th.destructive } else { th.muted_fg }))
                    .children(
                        p.summary
                            .omissions
                            .iter()
                            .enumerate()
                            .map(|(i, o)| line(SharedString::from(format!("relay-summary-omission-{i}")), o.text(), th.warning_fg)),
                    )
                    .into_any_element()
            }
        };
        let title = match (&self.shown, self.page) {
            (_, Page::NewThread) => tr("New thread with a summary", "Nouveau fil avec un résumé").to_string(),
            (Some(p), _) => preview_lines(p).title,
            (None, _) => tr("Preview the relay", "Aperçu du relais").to_string(),
        };
        let confirm_label = self.shown.as_ref().and_then(|p| preview_lines(p).confirm);
        let summary_bytes = self.summary.read(cx).value().len();
        let start_off = self.stale
            || self.shown.as_ref().is_none_or(|p| summary_bytes > p.summary.max_bytes)
            || self.summary.read(cx).value().trim().is_empty();
        let buttons = match self.page {
            Page::Preview => div()
                .flex()
                .flex_none()
                .justify_end()
                .gap(px(6.0))
                .child(action("relay-preview-cancel", tr("Cancel", "Annuler"), false, false, th).on_click(cx.listener(|this, _, w, cx| this.cancel(w, cx))))
                .when_some(confirm_label, |d, label| {
                    d.child(action("relay-preview-confirm", label, true, blocked, th).on_click(cx.listener(|this, _, w, cx| this.confirm(w, cx))))
                }),
            Page::NewThread => div()
                .flex()
                .flex_none()
                .justify_end()
                .gap(px(6.0))
                .child(action("relay-summary-back", tr("Back", "Retour"), false, false, th).on_click(cx.listener(|this, _, _, cx| this.show_page(Page::Preview, cx))))
                .child(
                    action("relay-summary-start", tr("Start the new thread", "Démarrer le nouveau fil"), true, start_off, th)
                        .on_click(cx.listener(|this, _, w, cx| this.start(w, cx))),
                ),
        };
        let focused = self.page == Page::Preview && self.reading.contains_focused(window, cx) && !self.reading.is_focused(window);
        let reveal = focused && !self.action_focused;
        self.action_focused = focused;
        let content = div()
            // Après Page suivante, Tab peut revenir à « Relire » (en tête)
            // ou « Nouveau fil » (après le titre).
            .when(reveal, |d| {
                let scroll = self.scroll.clone();
                let index = usize::from(!self.stale);
                d.on_children_prepainted(move |items, w, _| {
                    if let Some(row) = items.get(index) {
                        crate::thread::reveal_y(&scroll, *row, w);
                    }
                })
            })
            // La molette passe au formulaire seulement en bout de lecture.
            .on_scroll(cx.listener(|this, event: &gpui_kit::ScrollEvent, w, cx| {
                let mut offset = this.scroll.offset();
                let next = (offset.y + event.delta.pixel_delta(w.line_height()).y).clamp(-this.scroll.max_offset().y, px(0.));
                if next != offset.y {
                    offset.y = next;
                    this.scroll.set_offset(offset);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(6.))
            .when(self.stale, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            action("relay-preview-reread", tr("Review again", "Relire l’aperçu"), false, false, th)
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.reread(cx);
                                    this.focus_reading(w, cx);
                                })),
                        )
                        .child(line("relay-preview-stale", inser_agents::store::relay_stale_text(), th.warning_fg))
                )
            })
            .child(
                div()
                    .id("relay-preview-title")
                    .role(Role::Heading)
                    .aria_label(SharedString::from(title.clone()))
                    .th_role(typography::DIALOG_TITLE, &th)
                    .child(title.clone()),
            )
            .when(self.shown.is_some() && self.page == Page::Preview, |d| {
                d.child(
                    action("relay-preview-new-thread", tr("New thread with a summary…", "Nouveau fil avec un résumé…"), false, self.stale, th)
                        .on_click(cx.listener(|this, _, _, cx| this.show_page(Page::NewThread, cx))),
                )
            })
            .when(self.working, |d| {
                d.child(line(
                    "relay-preview-working",
                    tr(
                        "The agent is working. The preview will update when the turn ends.",
                        "L’agent travaille. L’aperçu sera actualisé à la fin du tour.",
                    ),
                    th.muted_fg,
                ))
            })
            .when_some(
                self.notice.clone().or_else(|| {
                    (self.followed_turn && self.shown.is_some() && !self.stale).then(|| tr("Preview updated.", "Aperçu actualisé.").into())
                }),
                |d, notice| d.child(line("relay-preview-notice", notice, th.warning_fg)),
            )
            .child(body);
        div()
            .id("relay-preview")
            .role(Role::Dialog)
            .aria_label(SharedString::from(title))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(6.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(th.border)
            .bg(th.popover)
            .th_role(typography::DIALOG_DESCRIPTION, &th)
            .text_color(th.foreground)
            .min_h_0()
            .child(
                div()
                    .id("relay-preview-body")
                    .test_support()
                    .track_focus(&self.reading)
                    .focus_visible(move |d| d.shadow(vec![focus_ring(th.ring)]))
                    .on_key_down(cx.listener(|this, event, w, cx| this.scroll_reading(event, w, cx)))
                    .track_scroll(&self.scroll)
                    .min_h_0()
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .child(content),
            )
            .child(buttons)
            .test_support()
    }
}

#[cfg(test)]
mod tests;
