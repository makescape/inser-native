//! Ce que des sessions supprimées laissent sur le disque (`AgentsStore::kept_copies`) : où est
//! chaque copie, pourquoi elle reste, et un bouton pour ouvrir son dossier. La même fenêtre sert au
//! Kernel et à Bash. Bash sait aussi les supprimer : les copies des sous-agents et le worktree de
//! la session se confirment séparément, car ce dernier contient le travail de l'utilisateur.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use inser_agents::harness::{KeptCopy, KeptCopyKind};
use inser_agents::store::{AgentsStore, KeptSession, kept_reason};
use inser_agents::toasts::{Tone as ToastTone, toast};
use inser_agents_ui::widgets::modal_focus::ModalFocus;
use inser_agents_ui::widgets::settings_ui::{Button, Tone};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::{Lucide, dialog, dialog_title};
use inser_ui::typography::{self, Typography as _};

pub struct KeptCopiesDialog {
    store: Entity<AgentsStore>,
    /// La session et la sorte de copies dont la suppression attend sa confirmation.
    confirming: Option<(String, KeptCopyKind)>,
    keys: ModalFocus,
    _store: Subscription,
}

fn open_label() -> &'static str {
    if cfg!(target_os = "macos") { tr("Open in Finder", "Ouvrir dans le Finder") } else { tr("Open folder", "Ouvrir le dossier") }
}

/// Le gestionnaire de fichiers se tait devant un dossier disparu : le dire ici.
fn open_copy(path: &str, cx: &mut App) {
    let folder = std::path::Path::new(path);
    if folder.is_dir() {
        cx.open_with_system(folder);
    } else {
        toast(cx, tr_format!("Folder not found: {path}", "Dossier introuvable : {path}"), ToastTone::Error, Default::default());
    }
}

fn whose(kind: KeptCopyKind) -> &'static str {
    match kind {
        KeptCopyKind::Session => tr("Folder of the session", "Dossier de la session"),
        KeptCopyKind::Agent => tr("Copy of a sub-agent", "Copie d’un sous-agent"),
    }
}

fn discard_label(kind: KeptCopyKind, count: usize) -> String {
    match (kind, count) {
        (KeptCopyKind::Session, _) => tr("Delete the folder of the session…", "Supprimer le dossier de la session…").into(),
        (KeptCopyKind::Agent, 1) => tr("Delete the copy of the sub-agent…", "Supprimer la copie du sous-agent…").into(),
        (KeptCopyKind::Agent, n) => tr_format!("Delete the {n} copies of the sub-agents…", "Supprimer les {n} copies des sous-agents…"),
    }
}

/// La question, et ce que la réponse fait perdre.
fn question(kind: KeptCopyKind, count: usize) -> (String, &'static str) {
    match (kind, count) {
        (KeptCopyKind::Session, _) => (
            tr("Delete the folder of this session?", "Supprimer le dossier de cette session ?").into(),
            tr(
                "It holds the work done in this session, yours included. What is nowhere else is lost for good.",
                "Il contient le travail fait dans cette session, le tien compris. Ce qui n’est nulle part ailleurs est perdu pour de bon.",
            ),
        ),
        (KeptCopyKind::Agent, 1) => (
            tr("Delete the copy of the sub-agent?", "Supprimer la copie du sous-agent ?").into(),
            tr("It holds changes that are not in the session’s folder. They are lost for good.", "Elle contient des changements absents du dossier de la session. Ils sont perdus pour de bon."),
        ),
        (KeptCopyKind::Agent, n) => (
            tr_format!("Delete the {n} copies of the sub-agents?", "Supprimer les {n} copies des sous-agents ?"),
            tr("They hold changes that are not in the session’s folder. They are lost for good.", "Elles contiennent des changements absents du dossier de la session. Ils sont perdus pour de bon."),
        ),
    }
}

impl KeptCopiesDialog {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let keys = ModalFocus::new(window, cx);
        let changes = cx.observe(&store, |this, store, cx| {
            // La copie à confirmer n'est peut-être plus là.
            let still = this.confirming.as_ref().is_some_and(|(id, kind)| {
                store.read(cx).kept_copies.iter().any(|session| session.task_id == *id && !session.of(*kind).is_empty())
            });
            if !still {
                this.confirming = None;
            }
            cx.notify();
        });
        Self { store, confirming: None, keys, _store: changes }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.dismiss_kept_copies(cx));
    }

    fn ask(&mut self, id: String, kind: KeptCopyKind, cx: &mut Context<Self>) {
        self.confirming = Some((id, kind));
        cx.notify();
    }

    fn keep(&mut self, cx: &mut Context<Self>) {
        self.confirming = None;
        cx.notify();
    }

    fn discard(&mut self, cx: &mut Context<Self>) {
        if let Some((id, kind)) = self.confirming.take() {
            self.store.update(cx, |s, cx| s.discard_kept(&id, kind, cx)).detach();
            cx.notify();
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            cx.stop_propagation();
            if self.confirming.is_some() { self.keep(cx) } else { self.close(cx) }
        }
    }

    pub(super) fn copy_row(copy: &KeptCopy, index: usize, here: bool, cx: &App) -> AnyElement {
        let t = *cx.tokens();
        let reason = kept_reason(copy);
        let path = copy.path.clone();
        div()
            .id(("kept-copy", index))
            .role(gpui_kit::Role::ListItem)
            .aria_label(SharedString::from(tr_format!("{}: {path}. {reason}", "{} : {path}. {reason}", whose(copy.kind))))
            .flex()
            .items_center()
            .gap(px(10.0))
            .rounded(px(6.0))
            .bg(t.panel)
            .border_1()
            .border_color(t.hairline)
            .px(px(10.0))
            .py(px(8.0))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(div().text_color(t.fg).child(whose(copy.kind)))
                    .child(div().text_role(typography::CODE_INLINE, cx).text_color(t.fg_muted).child(path.clone()))
                    .child(div().text_color(t.fg_soft).child(reason)),
            )
            .when(here, |d| {
                d.child(
                    Button::new(("kept-copy-open", index))
                        .label(open_label())
                        .name(tr_format!("{}: {path}", "{} : {path}", open_label()))
                        .on_click(move |_, _, cx| open_copy(&path, cx)),
                )
            })
            .test_support()
            .into_any_element()
    }

    fn session(&self, session: &KeptSession, first: usize, here: bool, cx: &Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let offered = self.store.read(cx).kept_discard_offered(session);
        let busy = session.discarding.is_some();
        let discards = [KeptCopyKind::Agent, KeptCopyKind::Session].into_iter().filter_map(|kind| {
            let count = session.of(kind).len();
            (offered && count > 0).then(|| {
                let id = session.task_id.clone();
                let name = match kind {
                    KeptCopyKind::Agent => "kept-discard-agents",
                    KeptCopyKind::Session => "kept-discard-session",
                };
                Button::new(SharedString::from(format!("{name}-{first}")))
                    .tone(Tone::Danger)
                    .label(discard_label(kind, count))
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| this.ask(id.clone(), kind, cx)))
            })
        }).collect::<Vec<_>>();
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(div().truncate().text_color(t.fg).child(tr_format!("“{}”", "« {} »", session.title)))
            .children(session.copies.iter().enumerate().map(|(i, copy)| Self::copy_row(copy, first + i, here, cx)))
            .when_some(session.error.clone(), |d, error| {
                d.child(
                    div()
                        .id(("kept-error", first))
                        .role(gpui_kit::Role::Label)
                        .aria_label(SharedString::from(error.clone()))
                        .text_color(t.diag_error)
                        .child(error)
                        .test_support(),
                )
            })
            .when(!discards.is_empty(), |d| d.child(div().flex().flex_wrap().justify_end().gap(px(6.0)).children(discards)))
            .into_any_element()
    }

    fn list(&self, cx: &Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let here = !s.bash_paths_remote();
        let busy = s.kept_copies.iter().any(|session| session.discarding.is_some());
        let intro = if here {
            tr(
                "The deletion is done. These copies of the project stay on the disk, because each holds something that is nowhere else.",
                "La suppression est faite. Ces copies du projet restent sur le disque, car chacune contient quelque chose qui n’est nulle part ailleurs.",
            )
        } else {
            tr(
                "The deletion is done. These copies of the project stay on the remote machine, because each holds something that is nowhere else.",
                "La suppression est faite. Ces copies du projet restent sur la machine distante, car chacune contient quelque chose qui n’est nulle part ailleurs.",
            )
        };
        let mut first = 0;
        let sessions: Vec<AnyElement> = s.kept_copies.iter().map(|session| {
            let shown = self.session(session, first, here, cx);
            first += session.copies.len();
            shown
        }).collect();
        div()
            .flex()
            .flex_col()
            .min_h_0()
            .child(
                div()
                    .id("kept-copies-body")
                    .role(gpui_kit::Role::List)
                    .aria_label(tr("Copies left on the disk", "Copies restées sur le disque"))
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .max_h(px(420.0))
                    .overflow_y_scroll()
                    .gap(px(12.0))
                    .px(px(16.0))
                    .py(px(12.0))
                    .text_role(typography::ROW_TITLE, cx)
                    .text_color(t.fg_soft)
                    .child(div().id("kept-copies-intro").role(gpui_kit::Role::Label).aria_label(intro).child(intro).test_support())
                    .children(sessions),
            )
            .child(
                div().flex().flex_none().justify_end().border_t_1().border_color(t.hairline).px(px(16.0)).py(px(10.0)).child(
                    Button::new("kept-copies-close")
                        .label(tr("Keep them and close", "Les garder et fermer"))
                        .disabled(busy)
                        .when(!busy, |b| b.track_focus(self.keys.close()))
                        .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                ),
            )
            .into_any_element()
    }

    fn confirmation(&self, session: &KeptSession, kind: KeptCopyKind, cx: &Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let copies = session.of(kind);
        let (_, lost) = question(kind, copies.len());
        div()
            .flex()
            .flex_col()
            .min_h_0()
            .child(
                div()
                    .id("kept-confirm-body")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .max_h(px(420.0))
                    .overflow_y_scroll()
                    .gap(px(8.0))
                    .px(px(16.0))
                    .py(px(12.0))
                    .text_role(typography::ROW_TITLE, cx)
                    .text_color(t.fg_soft)
                    .child(div().id("kept-confirm-lost").role(gpui_kit::Role::Label).aria_label(lost).child(lost).test_support())
                    .children(copies.into_iter().map(|copy| {
                        div()
                            .flex()
                            .flex_col()
                            .rounded(px(6.0))
                            .bg(t.panel)
                            .border_1()
                            .border_color(t.hairline)
                            .px(px(10.0))
                            .py(px(6.0))
                            .child(div().text_role(typography::CODE_INLINE, cx).text_color(t.fg_muted).child(copy.path.clone()))
                            .child(kept_reason(copy))
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .gap(px(8.0))
                    .border_t_1()
                    .border_color(t.hairline)
                    .px(px(16.0))
                    .py(px(10.0))
                    .child(Button::new("kept-confirm-keep").track_focus(self.keys.close()).label(tr("Keep", "Garder")).on_click(cx.listener(|this, _, _, cx| this.keep(cx))))
                    .child(
                        Button::new("kept-confirm-delete")
                            .tone(Tone::Danger)
                            .label(tr("Delete for good", "Supprimer pour de bon"))
                            .on_click(cx.listener(|this, _, _, cx| this.discard(cx))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for KeptCopiesDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let asked = self.confirming.clone().and_then(|(id, kind)| {
            let session = self.store.read(cx).kept_copies.iter().find(|session| session.task_id == id)?.clone();
            Some((session, kind))
        });
        let busy = self.store.read(cx).kept_copies.iter().any(|session| session.discarding.is_some());
        self.keys.show((asked.is_some(), busy), window, cx);
        let (title, body) = match &asked {
            Some((session, kind)) => (question(*kind, session.of(*kind).len()).0, self.confirmation(session, *kind, cx)),
            None => (tr("Copies left on the disk", "Copies restées sur le disque").to_string(), self.list(cx)),
        };
        crate::view::beside_nav(div(), 560.0, window, cx)
            .id("kept-copies-overlay")
            .key_context("AgentsOverlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            // Un clic à côté ne ferme pas : ces chemins ne sont dits qu'une fois.
            .occlude()
            .child(
                dialog(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().flex_none().text_color(t.fg_muted).child(Icon::new(Lucide::Folder).with_size(px(15.0))))
                        .child(dialog_title(title.clone(), cx).id("kept-copies-title").role(gpui_kit::Role::Heading).aria_label(title).test_support()),
                    body,
                    cx,
                )
                .id("kept-copies-card")
                .test_support()
                .track_focus(self.keys.card())
                .w(px(560.0))
                .max_w_full()
                .mx(px(16.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .capture_key_down(cx.listener(Self::on_key)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
