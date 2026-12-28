//! « Partager ce fil… » (US48 · AC-48.4) : un lien en lecture seule vers une copie figée d'un seul fil,
//! pour une autre copie d'Inser sur cet ordinateur.
//!
//! La fenêtre montre exactement ce qui sera copié avant de créer le lien, et dit qui peut l'ouvrir.
//! Les liens déjà créés pour ce fil se révoquent ici comme dans Réglages › Application.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement,
    Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, div, px,
};
use inser_agents::nearby::{Nearby, Place, opened_text, remaining};
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::modal_focus::ModalFocus;
use inser_agents_ui::widgets::settings_ui::{Button, CopyLine, FieldSelect, SelectOption, Tone};
use inser_core::harness::attachment::link;
use inser_core::harness::guest::thread::Preview;
use inser_core::harness::guest::{DURATIONS_MS, State};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::{Lucide, dialog, dialog_title};
use inser_ui::typography::{self, Typography as _};
use inser_workbench::MenuItem;

pub struct ShareThreadDialog {
    session: String,
    nearby: Entity<Nearby>,
    preview: Option<Result<Preview, String>>,
    duration: usize,
    keys: ModalFocus,
    _read: Task<()>,
    _nearby: Subscription,
}

fn duration_label(index: usize) -> &'static str {
    match index {
        0 => tr("1 hour", "1 heure"),
        1 => tr("1 day", "1 jour"),
        2 => tr("7 days", "7 jours"),
        _ => tr("30 days", "30 jours"),
    }
}

pub(crate) fn menu_label() -> &'static str {
    tr("Share this thread…", "Partager ce fil…")
}

/// L'entrée du menu d'une session. Un travailleur se lit dans le fil de son coordinateur.
pub(crate) fn menu_item(s: &AgentsStore, id: &str) -> Option<MenuItem> {
    let known = s.tasks.contains_key(id) && s.coordinator_in(id).is_none();
    let id = id.to_owned();
    known.then(|| {
        MenuItem::action(menu_label(), move |_, cx| {
            crate::dialogs::show_dialog(crate::dialogs::Dialog::ShareThread(id.clone()), cx);
        })
        .title(tr("Read only, on this computer", "Lecture seule, sur cet ordinateur"))
    })
}

/// Ce que l'expurgation et les bornes ont changé, à relire avant de partager.
fn changes_text(preview: &Preview) -> String {
    let mut text = tr_format!(
        "{} messages, up to turn {}. Later turns are never added. Tool calls and their output are left out.",
        "{} messages, jusqu’au tour {}. Les tours suivants ne s’ajoutent jamais. Les appels d’outils et leurs sorties sont exclus.",
        preview.messages.len(),
        preview.last_turn
    );
    match preview.attached {
        0 => {}
        1 => text.push_str(tr(" 1 attached file or image is left out.", " 1 fichier ou image joint n’est pas partagé.")),
        n => text.push_str(&tr_format!(" {n} attached files or images are left out.", " {n} fichiers ou images joints ne sont pas partagés.")),
    }
    match preview.secrets {
        0 => {}
        1 => text.push_str(tr(" 1 secret was replaced with […].", " 1 secret est remplacé par […].")),
        n => text.push_str(&tr_format!(" {n} secrets were replaced with […].", " {n} secrets sont remplacés par […].")),
    }
    match preview.redacted {
        0 => {}
        1 => text.push_str(tr(" 1 private passage was replaced with […].", " 1 passage privé est remplacé par […].")),
        n => text.push_str(&tr_format!(" {n} private passages were replaced with […].", " {n} passages privés sont remplacés par […].")),
    }
    if preview.clipped > 0 {
        text.push_str(&tr_format!(" {} long messages are cut.", " {} messages longs sont coupés.", preview.clipped));
    }
    text
}

/// Ce que le masquage ne voit pas, dit à chaque fois : un compte nul n'est pas une garantie.
fn limits_text() -> &'static str {
    tr(
        "Common secret formats are hidden. A password written in a sentence, a client name or private code can remain: read the copy before sharing, everything else is copied as is.",
        "Les formats courants de secrets sont masqués. Un mot de passe écrit dans une phrase, un nom de client ou du code privé peut rester : relis la copie avant de partager, tout le reste est copié tel quel.",
    )
}

impl ShareThreadDialog {
    pub fn new(session: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let nearby = Nearby::global(cx);
        let read = nearby.update(cx, |n, cx| {
            n.refresh(cx);
            n.preview(&session, cx)
        });
        let read = cx.spawn(async move |this, cx| {
            let preview = read.await;
            let _ = this.update(cx, |d: &mut Self, cx| {
                d.preview = Some(preview);
                cx.notify();
            });
        });
        let observe = cx.observe(&nearby, |_, _, cx| cx.notify());
        Self { session, nearby, preview: None, duration: 0, keys: ModalFocus::new(window, cx), _read: read, _nearby: observe }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        // Le lien ne se remontre pas : il disparaît avec la fenêtre.
        self.nearby.update(cx, |n, cx| n.hide_link(cx));
        crate::dialogs::Dialogs::global(cx).update(cx, |d, cx| d.close(cx));
    }

    fn share(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(preview)) = self.preview.clone() else { return };
        let duration = DURATIONS_MS[self.duration];
        self.nearby.update(cx, |n, cx| n.share(preview, duration, cx));
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            cx.stop_propagation();
            self.close(cx);
        }
    }

    fn text(&self, id: &'static str, text: impl Into<String>, color: gpui_kit::Rgba) -> AnyElement {
        let text: String = text.into();
        div().id(id).role(Role::Status).aria_label(text.clone()).text_color(color).child(text).test_support().into_any_element()
    }

    fn body(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let mut parts = vec![self.text("share-thread-reach", link::thread_reach(), t.fg_soft)];
        let (open, note, link, shares) = {
            let n = self.nearby.read(cx);
            let shares: Vec<_> = n.overview.as_ref().map(|o| o.shares.clone()).unwrap_or_default();
            let link = n.shared.as_ref().filter(|(session, _)| *session == self.session).and_then(|(_, link)| link.url());
            (n.is_open(), n.note_at(Place::Share).or(n.note_at(Place::Host)).cloned(), link, shares)
        };
        if let Some(note) = note {
            parts.push(self.text("share-thread-note", note.text, if note.error { t.diag_error } else { t.fg_soft }));
        }
        if !open {
            parts.push(self.text(
                "share-thread-closed",
                tr(
                    "Access to this computer is closed, so nobody could open a link. Opening it also lets paired copies read again.",
                    "L’accès à cet ordinateur est fermé : personne ne pourrait ouvrir un lien. L’ouvrir permet aussi aux copies associées de relire.",
                ),
                t.diag_warning,
            ));
        }
        if let Some(url) = link {
            parts.push(self.text(
                "share-thread-created",
                tr(
                    "Link created. Copy it now: it is not shown again. Paste it in the other copy of Inser, under Settings › Application › Read a shared thread.",
                    "Lien créé. Copie-le maintenant : il ne sera plus affiché. Colle-le dans l’autre copie d’Inser, sous Réglages › Application › Lire un fil partagé.",
                ),
                t.fg,
            ));
            parts.push(
                div()
                    .id("share-thread-link")
                    .role(Role::Label)
                    .aria_label(url.clone())
                    .child(CopyLine::new("share-thread-link-line", url, tr("Copy the link", "Copier le lien")))
                    .test_support()
                    .into_any_element(),
            );
        }
        match &self.preview {
            None => parts.push(self.text("share-thread-reading", tr("Preparing the copy…", "Préparation de la copie…"), t.fg_muted)),
            Some(Err(reason)) => parts.push(self.text("share-thread-refused", reason.clone(), t.diag_error)),
            Some(Ok(preview)) => {
                parts.push(self.text("share-thread-changes", changes_text(preview), t.fg_soft));
                parts.push(self.text("share-thread-limits", limits_text(), t.diag_warning));
                parts.push(self.preview(preview, cx));
            }
        }
        let now = inser_agents::now_ms();
        for share in shares.into_iter().filter(|s| s.session == self.session && s.state == State::Active) {
            let text = tr_format!(
                "Active link · up to turn {} · {} · {}",
                "Lien actif · jusqu’au tour {} · {} · {}",
                share.last_turn,
                remaining(share.expires_ms, now),
                opened_text(share.opened)
            );
            let id = share.id.clone();
            parts.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .id(SharedString::from(format!("share-thread-active-{id}")))
                            .role(Role::Status)
                            .aria_label(text.clone())
                            .flex_1()
                            .min_w_0()
                            .child(text)
                            .test_support(),
                    )
                    .child(
                        Button::new(SharedString::from(format!("share-thread-revoke-{id}")))
                            .tone(Tone::Warn)
                            .label(tr("Revoke this link", "Révoquer ce lien"))
                            .on_click(cx.listener(move |d, _, _, cx| d.nearby.update(cx, |n, cx| n.revoke_share(&id, cx)))),
                    )
                    .into_any_element(),
            );
        }
        parts
    }

    fn preview(&self, preview: &Preview, cx: &App) -> AnyElement {
        let t = *cx.tokens();
        div()
            .id("share-thread-preview")
            .role(Role::List)
            .aria_label(tr_format!("What the reader sees: {}", "Ce que le lecteur voit : {}", preview.title))
            .max_h(px(220.0))
            .overflow_y_scroll()
            .rounded(px(6.0))
            .bg(t.panel)
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(div().text_color(t.fg).child(preview.title.clone()))
            .children(preview.messages.iter().enumerate().map(|(i, m)| {
                let who = m.author.reader_label();
                div()
                    .id(("share-thread-message", i))
                    .role(Role::ListItem)
                    .aria_label(tr_format!("{}: {}", "{} : {}", who, m.text))
                    .child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(who))
                    .child(div().text_color(t.fg_soft).child(m.text.clone()))
            }))
            .test_support()
            .into_any_element()
    }

    fn actions(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let (open, busy) = {
            let n = self.nearby.read(cx);
            (n.is_open(), n.is_busy("share"))
        };
        let ready = matches!(self.preview, Some(Ok(_)));
        let options = (0..DURATIONS_MS.len()).map(|i| SelectOption::new(i.to_string(), duration_label(i))).collect();
        let view = cx.entity().downgrade();
        let duration = FieldSelect::new("share-thread-duration", options, Some(self.duration.to_string().into()), move |value, _, cx| {
            let Ok(index) = value.parse::<usize>() else { return };
            let _ = view.update(cx, |d, cx| {
                d.duration = index.min(DURATIONS_MS.len() - 1);
                cx.notify();
            });
        })
        .name(tr("Link duration", "Durée du lien"))
        .width(px(120.0))
        .compact();
        let main = if open {
            Button::new("share-thread-create")
                .tone(Tone::Raised)
                .label(tr("Create the link", "Créer le lien"))
                .disabled(!ready || busy)
                .when(ready && !busy, |b| b.track_focus(self.keys.main()))
                .on_click(cx.listener(|d, _, _, cx| d.share(cx)))
        } else {
            // Ouvrir l'accès est un choix à part : jamais une conséquence d'Entrée.
            Button::new("share-thread-open")
                .tone(Tone::Raised)
                .label(tr("Open access to this computer", "Ouvrir l’accès à cet ordinateur"))
                .on_click(cx.listener(|d, _, _, cx| d.nearby.update(cx, |n, cx| n.open(cx))))
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .border_t_1()
            .border_color(t.hairline)
            .px(px(16.0))
            .py(px(10.0))
            .child(duration)
            .child(div().flex_1())
            .child(
                Button::new("share-thread-close")
                    .tone(Tone::Ghost)
                    .label(tr("Close", "Fermer"))
                    .track_focus(self.keys.close())
                    .on_click(cx.listener(|d, _, _, cx| d.close(cx))),
            )
            .child(main)
            .into_any_element()
    }
}

impl Render for ShareThreadDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let ready = matches!(self.preview, Some(Ok(_)));
        let open = self.nearby.read(cx).is_open();
        self.keys.show((ready, open), window, cx);
        let title = tr("Share this thread, read only", "Partager ce fil en lecture seule");
        let (parts, actions) = (self.body(cx), self.actions(cx));
        let body = div()
            .flex()
            .flex_col()
            .min_h_0()
            .child(
                div()
                    .id("share-thread-body")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .max_h(px(480.0))
                    .overflow_y_scroll()
                    .gap(px(10.0))
                    .px(px(16.0))
                    .py(px(12.0))
                    .text_role(typography::ROW_TITLE, cx)
                    .text_color(t.fg_soft)
                    .children(parts),
            )
            .child(actions)
            .into_any_element();
        crate::view::beside_nav(div(), 560.0, window, cx)
            .id("share-thread-overlay")
            .key_context("AgentsOverlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            // Un clic à côté ne ferme pas : le lien n'est montré qu'une fois.
            .occlude()
            .child(
                dialog(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().flex_none().text_color(t.fg_muted).child(Icon::new(Lucide::ExternalLink).with_size(px(15.0))))
                        .child(dialog_title(title, cx).id("share-thread-title").role(Role::Heading).aria_label(title).test_support()),
                    body,
                    cx,
                )
                .id("share-thread-card")
                .test_support()
                .track_focus(self.keys.card())
                .w(px(560.0))
                .max_w_full()
                .mx(px(16.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .capture_key_down(cx.listener(Self::on_key)),
            )
    }
}

#[cfg(test)]
mod tests;
