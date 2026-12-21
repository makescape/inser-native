//! Dialogues du Remote SSH (features/remote/RemoteDialogs.tsx) : étapes de connexion
//! (« Connexion… », hôte inconnu, phrase de passe ou mot de passe, erreur) et choix du dossier
//! distant. Un seul dialogue à la fois, au-dessus de la fenêtre (couche des dialogues de
//! gpui-kit) ; Échap ou un clic dehors annule.
//!
//! La couche des dialogues est une pile sans identifiant (`close_dialog` ferme le plus récent) :
//! le dialogue du Remote ne se ferme que s'il est au-dessus (le focus est dans son contenu) ;
//! sinon (un autre dialogue s'est ouvert par-dessus, ex. renommer, enregistrer sous), la
//! fermeture attend que le focus lui revienne, à la fermeture de l'autre.

use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::component::input::{Enter, IndentInline, InputEvent, InputState, MoveDown, MoveRight, MoveUp};
use gpui_kit::component::{Icon, Sizable, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, Focusable, FontWeight, Global, InteractiveElement, IntoElement, ParentElement,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window,
    WindowId, div, px,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_core::backend::ssh::ConnectError;
use inser_ui::TokensExt;
use inser_ui::appearance::FONT_MONO;
use inser_ui::typography::{self, Typography as _};
use inser_ui::primitives::{Lucide, dialog_layout, style_kit_dialog};
use inser_ui::workspace::WorkspaceHandle;

use crate::model::OpenMode;
use crate::path_complete::{
    self, Candidate, Completion, completion_candidates, filter_matches, ghost_text, join_path, normalize_path,
    split_input, tab_completion, with_slash,
};
use crate::store::{Flow, Picker, Remote, RemoteHandle};
use crate::ui::{self, actions, dl_row, modal_header, mono, primary_button, secondary_button};

/// Hauteur d'une ligne de la liste des dossiers.
const ROW: f32 = 26.0;
/// Délai avant de lister le dossier tapé : on attend une pause dans la frappe.
const BROWSE_DELAY: Duration = Duration::from_millis(150);

/// Hôtes de dialogue, un par fenêtre.
#[derive(Default)]
struct Hosts(HashMap<WindowId, Entity<DialogHost>>);

impl Global for Hosts {}

/// Assure qu'une fenêtre montre les dialogues du Remote SSH.
pub fn ensure_host(window: &mut Window, cx: &mut App) {
    let id = window.window_handle().window_id();
    if !cx.has_global::<Hosts>() {
        cx.set_global(Hosts::default());
    }
    if cx.global::<Hosts>().0.contains_key(&id) {
        return;
    }
    let host = cx.new(|cx| DialogHost::new(window, cx));
    cx.global_mut::<Hosts>().0.insert(id, host);
}

/// Ouvre et ferme le dialogue de la fenêtre selon l'état du store.
pub struct DialogHost {
    shown: bool,
    /// Fermeture demandée alors qu'un autre dialogue le recouvrait.
    close_pending: bool,
    /// Fermé par l'utilisateur : pas rouvert tant que le store ne s'est pas vidé.
    suppressed: bool,
    content: Entity<DialogContent>,
    _observe: Subscription,
}

impl DialogHost {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let remote = RemoteHandle::get(cx);
        let observe = cx.observe_in(&remote, window, |this, _, window, cx| this.sync(window, cx));
        let content = cx.new(|cx| DialogContent::new(window, cx));
        let focus = content.read(cx).focus.clone();
        // Le focus revient au contenu : l'autre dialogue s'est fermé, la fermeture en attente a lieu.
        cx.on_focus_in(&focus, window, |this: &mut Self, window, cx| {
            if this.close_pending {
                this.close_pending = false;
                if this.shown {
                    this.shown = false;
                    window.close_dialog(cx);
                }
            }
        })
        .detach();
        let mut this = Self { shown: false, close_pending: false, suppressed: false, content, _observe: observe };
        this.sync(window, cx);
        this
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let remote = RemoteHandle::get(cx);
        let want = {
            let r = remote.read(cx);
            r.flow.is_some() || r.picker.is_some()
        };
        if !want {
            self.suppressed = false;
        }
        if want && self.shown && self.close_pending {
            // Rouvert avant que la fermeture en attente ait eu lieu : le dialogue reste.
            self.close_pending = false;
        }
        if want && !self.shown && !self.suppressed {
            self.shown = true;
            self.close_pending = false;
            let content = self.content.clone();
            let host = cx.entity().downgrade();
            window.open_dialog(cx, move |dialog, _, cx| {
                let wide = RemoteHandle::get(cx).read(cx).flow.is_none();
                let host = host.clone();
                style_kit_dialog(dialog, cx)
                    .w(px(if wide { 560.0 } else { 460.0 }))
                    .centered()
                    .close_button(false)
                    .on_ok(|_, _, _| false)
                    .on_close(move |_, _, cx| {
                        if let Some(host) = host.upgrade() {
                            host.update(cx, |h, _| {
                                h.shown = false;
                                h.suppressed = true;
                            });
                        }
                        dismiss(cx);
                    })
                    .child(content.clone())
            });
            // Le focus part dans le contenu (le champ du secret ou du chemin le prend ensuite).
            let focus = self.content.read(cx).focus.clone();
            window.focus(&focus, cx);
        } else if !want && self.shown && !self.close_pending {
            let focus = self.content.read(cx).focus.clone();
            let on_top = window.focused(cx).is_none() || focus.contains_focused(window, cx);
            if on_top {
                self.shown = false;
                window.close_dialog(cx);
            } else {
                self.close_pending = true;
            }
        }
    }
}

impl Render for DialogHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Échap, clic dehors : annule la connexion ou ferme le sélecteur.
fn dismiss(cx: &mut App) {
    let remote = RemoteHandle::get(cx);
    remote.update(cx, |r, cx| {
        if r.flow.is_some() {
            r.cancel_flow(cx);
        } else if r.picker.is_some() {
            r.close_picker(cx);
        }
    });
}

fn with_remote(cx: &mut App, f: impl FnOnce(&mut Remote, &mut Context<Remote>)) {
    let remote = RemoteHandle::get(cx);
    remote.update(cx, f);
}

/// Contenu du dialogue : rendu d'après le store.
pub struct DialogContent {
    /// Focus du contenu : dit si le dialogue est au-dessus de la pile.
    focus: FocusHandle,
    secret: Entity<InputState>,
    path: Entity<InputState>,
    /// Jeton de la demande de secret montrée (champ vidé et focalisé à chaque nouvelle).
    secret_token: Option<u32>,
    picker_open: bool,
    picker_path: Option<String>,
    active: Option<usize>,
    browse_task: Option<Task<()>>,
    list_scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

impl DialogContent {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let secret = cx.new(|cx| InputState::new(window, cx).masked(true));
        let path = cx.new(|cx| InputState::new(window, cx));
        let remote = RemoteHandle::get(cx);
        let subs = vec![
            cx.observe_in(&remote, window, |this, _, window, cx| this.sync(window, cx)),
            cx.subscribe_in(&secret, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.submit_secret(window, cx);
                }
            }),
            cx.subscribe_in(&path, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::Change = event {
                    this.path_changed(window, cx);
                }
            }),
        ];
        let mut this = Self {
            focus: cx.focus_handle(),
            secret,
            path,
            secret_token: None,
            picker_open: false,
            picker_path: None,
            active: None,
            browse_task: None,
            list_scroll: ScrollHandle::new(),
            _subs: subs,
        };
        this.sync(window, cx);
        this
    }

    /// Suit le store : champ du secret vidé à chaque demande, champ du chemin à l'ouverture du
    /// sélecteur et quand le store change de dossier (dossier mémorisé disparu → personnel).
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (flow, picker) = {
            let r = RemoteHandle::get(cx).read(cx);
            (r.flow.clone(), r.picker.clone())
        };
        let token = match &flow {
            Some(Flow::Secret { token, .. }) => Some(*token),
            _ => None,
        };
        if token != self.secret_token {
            self.secret_token = token;
            // Le secret n'est gardé que le temps de la saisie.
            self.secret.update(cx, |s, cx| s.set_value("", window, cx));
            if token.is_some() {
                let focus = self.secret.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
        }
        match picker {
            Some(p) if flow.is_none() => {
                let opened = !self.picker_open;
                self.picker_open = true;
                let follow = opened || {
                    let text = self.path.read(cx).value().to_string();
                    self.picker_path.as_deref() != Some(p.path.as_str())
                        && split_input(&text, &p.info.home).dir != normalize_path(&p.path)
                };
                self.picker_path = Some(p.path.clone());
                if follow {
                    let text = with_slash(&p.path);
                    self.path.update(cx, |s, cx| s.replace_all(text, window, cx));
                    self.active = None;
                }
                if opened {
                    let focus = self.path.read(cx).focus_handle(cx);
                    window.focus(&focus, cx);
                }
            }
            Some(_) => {}
            None => {
                self.picker_open = false;
                self.picker_path = None;
                self.active = None;
            }
        }
        cx.notify();
    }

    fn submit_secret(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Champ vide : chaîne vide comme avant (`None` voudrait dire « passer cette clé »).
        let secret = self.secret.read(cx).value().to_string();
        self.secret.update(cx, |s, cx| s.set_value("", window, cx));
        with_remote(cx, |r, _| r.answer_secret(Some(secret)));
    }

    // --- Sélecteur ----------------------------------------------------------------------------

    fn picker(&self, cx: &App) -> Option<Picker> {
        RemoteHandle::get(cx).read(cx).picker.clone()
    }

    /// État dérivé du sélecteur : liste filtrée, suggestion, dossier choisi.
    fn derive(&self, picker: &Picker, cx: &App) -> Derived {
        let input = self.path.read(cx).value().to_string();
        let split = split_input(&input, &picker.info.home);
        let current = normalize_path(&picker.path);
        // La liste affichée est bien celle du dossier tapé.
        let listed = split.dir == current && !picker.loading && picker.error.is_none();
        let matches = if listed { filter_matches(&picker.entries, &split.prefix) } else { Vec::new() };
        let candidates = completion_candidates(&matches, &split.prefix);
        let highlighted = self.active.and_then(|i| matches.get(i)).cloned();
        let exact = (!split.prefix.is_empty()).then(|| matches.iter().find(|m| m.name == split.prefix).cloned()).flatten();
        let suggestion =
            highlighted.clone().or_else(|| (!split.prefix.is_empty()).then(|| candidates.first().cloned()).flatten());
        // Ce qu'ouvrirait « Ouvrir » : l'élément surligné, le nom tapé s'il existe, ou le
        // dossier listé quand la saisie se termine par `/`.
        let chosen = if !listed {
            None
        } else if let Some(h) = &highlighted {
            Some(h.path.clone())
        } else if !split.prefix.is_empty() {
            exact.as_ref().map(|e| e.path.clone())
        } else {
            Some(current.clone())
        };
        Derived { input, split, current, listed, matches, candidates, highlighted, exact, suggestion, chosen }
    }

    fn path_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Une autre saisie, une autre liste : plus rien n'est surligné.
        self.active = None;
        let Some(picker) = self.picker(cx) else { return };
        let d = self.derive(&picker, cx);
        if d.split.dir == d.current {
            self.browse_task = None;
        } else {
            // Le dossier tapé est listé après une courte pause ; la saisie suivante annule.
            let dir = d.split.dir.clone();
            self.browse_task = Some(cx.spawn_in(window, async move |_, cx| {
                cx.background_executor().timer(BROWSE_DELAY).await;
                let _ = cx.update(|_, cx| with_remote(cx, |r, cx| r.browse(dir, cx).detach()));
            }));
        }
        cx.notify();
    }

    /// Aller dans un dossier : le champ se termine par `/` et la liste suit.
    fn go(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = with_slash(path);
        self.path.update(cx, |s, cx| s.replace_all(text, window, cx));
        let dir = normalize_path(path);
        self.picker_path = Some(dir.clone());
        with_remote(cx, |r, cx| r.browse(dir, cx).detach());
    }

    /// Applique une complétion au dernier segment ; un dossier complet est listé aussitôt.
    fn accept(&mut self, dir_raw: &str, completion: Completion, window: &mut Window, cx: &mut Context<Self>) {
        let text = format!("{dir_raw}{}{}", completion.text, if completion.path.is_some() { "/" } else { "" });
        self.path.update(cx, |s, cx| s.replace_all(text, window, cx));
        if let Some(path) = completion.path {
            self.picker_path = Some(path.clone());
            with_remote(cx, |r, cx| r.browse(path, cx).detach());
        }
    }

    fn caret_at_end(&self, cx: &App) -> bool {
        let state = self.path.read(cx);
        state.cursor() == state.value().len()
    }

    fn open(&mut self, chosen: Option<String>, mode: Option<OpenMode>, cx: &mut Context<Self>) {
        if let Some(path) = chosen {
            with_remote(cx, |r, cx| r.open_folder(path, mode, cx));
        }
    }

    fn on_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.picker(cx) else { return };
        let len = self.derive(&picker, cx).matches.len();
        if len == 0 {
            return;
        }
        self.active = match self.active {
            None => Some(len - 1),
            Some(0) => None,
            Some(i) => Some(i - 1),
        };
        self.scroll_to_active();
        cx.stop_propagation();
        cx.notify();
    }

    fn on_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.picker(cx) else { return };
        let len = self.derive(&picker, cx).matches.len();
        if len == 0 {
            return;
        }
        self.active = Some(self.active.map_or(0, |i| (i + 1).min(len - 1)));
        self.scroll_to_active();
        cx.stop_propagation();
        cx.notify();
    }

    fn scroll_to_active(&self) {
        if let Some(i) = self.active {
            self.list_scroll.scroll_to_item(i);
        }
    }

    fn on_tab(&mut self, _: &IndentInline, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.picker(cx) else { return };
        let d = self.derive(&picker, cx);
        // Rien à compléter : Tab passe au bouton suivant.
        let Some(completion) = tab_completion(&d.split.prefix, &d.candidates, d.highlighted.as_ref()) else {
            return;
        };
        cx.stop_propagation();
        self.accept(&d.split.dir_raw, completion, window, cx);
    }

    fn on_right(&mut self, _: &MoveRight, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.picker(cx) else { return };
        let d = self.derive(&picker, cx);
        let Some(suggestion) = d.suggestion.filter(|_| self.caret_at_end(cx)) else {
            return;
        };
        cx.stop_propagation();
        self.accept(&d.split.dir_raw, Completion { text: suggestion.name, path: Some(suggestion.path) }, window, cx);
    }

    fn on_enter(&mut self, action: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.picker(cx) else { return };
        cx.stop_propagation();
        let d = self.derive(&picker, cx);
        if action.secondary {
            self.open(d.chosen, None, cx);
        } else if let Some(h) = &d.highlighted {
            self.go(&h.path, window, cx);
        } else if !d.split.prefix.is_empty() {
            // Nom complet tapé : on y entre ; dossier pas encore listé : on essaie le chemin tel quel.
            if let Some(e) = &d.exact {
                self.go(&e.path, window, cx);
            } else if !d.listed {
                self.go(&join_path(&d.split.dir, &d.split.prefix), window, cx);
            }
        } else if d.split.dir != d.current {
            self.go(&d.split.dir, window, cx);
        } else if d.listed {
            self.open(Some(d.current), None, cx);
        }
    }

    // --- Rendu --------------------------------------------------------------------------------

    fn render_flow(&mut self, flow: Flow, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let cancel = |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| with_remote(cx, |r, cx| r.cancel_flow(cx));
        let (fg, muted): (gpui_kit::Hsla, gpui_kit::Hsla) = (t.fg.into(), t.fg_muted.into());
        match flow {
            Flow::Connecting { label } => dialog_layout(
                modal_header(Lucide::LoaderCircle, t.fg_muted.into(), tr_format!("Connecting to {label}…", "Connexion à {label}…"), cx),
                div()
                    .flex()
                    .flex_col()
                    .child({
                        let message = tr(
                            "Opening the connection, verifying the host key and authenticating.",
                            "Ouverture de la connexion, vérification de la clé de l'hôte et authentification.",
                        );
                        div()
                            .id("flow-connecting")
                            .role(gpui_kit::Role::Label)
                            .aria_label(message)
                            .px(px(16.0))
                            .py(px(12.0))
                            .text_color(t.fg_muted)
                            .child(message)
                    })
                    .child(actions(vec![secondary_button("flow-cancel", tr("Cancel", "Annuler"), false, cx, cancel)])),
                cx,
            )
            .into_any_element(),
            Flow::HostKey { host, port, fingerprint, algorithm, other_types, .. } => {
                let place = if port == 22 { host } else { format!("{host}:{port}") };
                dialog_layout(
                    modal_header(Lucide::ShieldQuestionMark, t.fg_muted.into(), tr("Unknown host", "Hôte inconnu"), cx),
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(12.0))
                                .px(px(16.0))
                                .py(px(12.0))
                                .child(div().child(ui::rich(vec![
                                    (tr("This is your first connection to ", "Première connexion à ").into(), false, fg),
                                    (place, true, fg),
                                    (tr(". Its identity cannot be verified yet.", " : son identité ne peut pas encore être vérifiée.").into(), false, fg),
                                ])))
                                .child(div().child(ui::rich(vec![
                                    (tr(
                                        "Before continuing, compare this fingerprint with the one from the server administrator (",
                                        "Comparez l'empreinte ci-dessous avec celle communiquée par l'administrateur du serveur (",
                                    ).into(), false, muted),
                                    ("ssh-keygen -lf".into(), true, muted),
                                    (tr(" on the server).", " sur le serveur) avant de continuer.").into(), false, muted),
                                ])))
                                .when(other_types, |d| {
                                    let message =
                                        tr(
                                            "Other keys are already saved for this host. It’s unusual for it to present a different key type.",
                                            "D'autres clés sont déjà enregistrées pour cet hôte : qu'il présente une clé d'un autre type est inhabituel.",
                                        );
                                    d.child(div().id("flow-hostkey-warning").role(gpui_kit::Role::Label).aria_label(message).text_color(t.danger).child(message))
                                })
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.0))
                                        .rounded(px(6.0))
                                        .border_1()
                                        .border_color(t.hairline)
                                        .px(px(12.0))
                                        .py(px(8.0))
                                        .text_size(typography::scaled(typography::size::XS, cx))
                                        .child(dl_row("Type", 80.0, algorithm, cx))
                                        .child(dl_row(tr("Fingerprint", "Empreinte"), 80.0, fingerprint, cx)),
                                )
                                .child(
                                    div()
                                        .text_size(typography::scaled(typography::size::XS, cx))
                                        .text_color(t.fg_faint)
                                        .child(tr(
                                            "Continuing will add this key to ~/.ssh/known_hosts.",
                                            "Si vous continuez, la clé sera ajoutée à ~/.ssh/known_hosts.",
                                        )),
                                ),
                        )
                        .child(actions(vec![
                            secondary_button("flow-cancel", tr("Cancel", "Annuler"), false, cx, cancel),
                            primary_button("flow-trust", tr("Trust and continue", "Faire confiance et continuer"), false, cx, |_, _, cx| {
                                with_remote(cx, |r, _| r.trust_host())
                            }),
                        ])),
                    cx,
                )
                .into_any_element()
            }
            Flow::Secret { label, prompt, .. } => {
                let passphrase = serde_json::to_value(prompt.kind).ok().and_then(|v| v.as_str().map(str::to_string)).as_deref()
                    == Some("passphrase");
                let title = if passphrase {
                    tr("Key passphrase", "Phrase de passe de la clé").to_string()
                } else {
                    tr_format!("Password for {}", "Mot de passe pour {}", prompt.subject)
                };
                let entity = cx.entity().downgrade();
                let mut buttons = vec![secondary_button("flow-cancel", tr("Cancel", "Annuler"), false, cx, cancel)];
                if passphrase {
                    buttons.push(secondary_button("flow-skip", tr("Skip this key", "Passer cette clé"), false, cx, |_, _, cx| {
                        with_remote(cx, |r, _| r.answer_secret(None))
                    }));
                }
                buttons.push(primary_button("flow-submit", tr("Connect", "Se connecter"), false, cx, move |_, window, cx| {
                    if let Some(e) = entity.upgrade() {
                        e.update(cx, |this, cx| this.submit_secret(window, cx));
                    }
                }));
                dialog_layout(
                    modal_header(Lucide::KeyRound, t.fg_muted.into(), title, cx),
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.0))
                                .px(px(16.0))
                                .py(px(12.0))
                                .child(div().child(if passphrase {
                                    ui::rich(vec![
                                        (tr("The key ", "La clé ").into(), false, muted),
                                        (prompt.subject.clone(), true, fg),
                                        (tr(" is encrypted.", " est chiffrée.").into(), false, muted),
                                    ])
                                } else {
                                    ui::rich(vec![(tr("Connecting to ", "Connexion à ").into(), false, muted), (label, true, fg), (".".into(), false, muted)])
                                }))
                                .when(prompt.retry, |d| {
                                    let message = if passphrase { tr("Incorrect passphrase. Try again.", "Phrase de passe incorrecte. Réessayez.") } else { tr("Password rejected. Try again.", "Mot de passe refusé. Réessayez.") };
                                    d.child(div().id("flow-secret-error").role(gpui_kit::Role::Label).aria_label(message).text_color(t.danger).child(message))
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .h(px(32.0))
                                        .px(px(8.0))
                                        .rounded(px(6.0))
                                        .bg(t.fills().field)
                                        .border_1()
                                        .border_color(t.hairline)
                                        .child(inser_ui::field::bare_input(&self.secret, typography::INPUT, cx)),
                                )
                                .child(
                                    div()
                                        .text_size(typography::scaled(typography::size::XS, cx))
                                        .text_color(t.fg_faint)
                                        .child(tr(
                                            "Sent only to the SSH connection. Never saved or logged.",
                                            "Transmis uniquement à la connexion SSH, jamais enregistré ni journalisé.",
                                        )),
                                ),
                        )
                        .child(actions(buttons)),
                    cx,
                )
                .into_any_element()
            }
            Flow::Error { label, error } => self.render_error(label, error, cx),
        }
    }

    fn render_error(&self, label: String, error: ConnectError, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let (title, mismatch, retry) = error_header(&error);
        let icon = if mismatch { Lucide::ShieldAlert } else { Lucide::ServerCrash };
        let close = |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| with_remote(cx, |r, cx| r.cancel_flow(cx));
        let mut buttons = vec![if retry {
            secondary_button("flow-close", tr("Close", "Fermer"), false, cx, close)
        } else {
            primary_button("flow-close", tr("Close", "Fermer"), false, cx, close)
        }];
        if retry {
            buttons.push(primary_button("flow-retry", tr("Retry", "Réessayer"), false, cx, |_, _, cx| with_remote(cx, |r, _| r.retry())));
        }
        dialog_layout(
            modal_header(icon, t.danger.into(), title, cx),
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .px(px(16.0))
                        .py(px(12.0))
                        .child(div().text_color(t.fg_muted).child(label))
                        .child({
                            let message = error.message().to_string();
                            div().id("flow-error-message").role(gpui_kit::Role::Label).aria_label(message.clone()).text_color(t.fg).child(message)
                        })
                        .when_some(
                            match &error {
                                ConnectError::HostKeyMismatch { fingerprint, known_hosts, line, .. } => {
                                    Some((fingerprint.clone(), tr_format!("{known_hosts}, line {line}", "{known_hosts}, ligne {line}")))
                                }
                                _ => None,
                            },
                            |d, (fingerprint, place)| {
                                d.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.0))
                                        .rounded(px(6.0))
                                        .border_1()
                                        .border_color(t.hairline)
                                        .px(px(12.0))
                                        .py(px(8.0))
                                        .text_size(typography::scaled(typography::size::XS, cx))
                                        .child(dl_row(tr("Received key", "Clé reçue"), 96.0, fingerprint, cx))
                                        .child(dl_row(tr("Stored at", "Enregistrée"), 96.0, place, cx)),
                                )
                            },
                        ),
                )
                .child(actions(buttons)),
            cx,
        )
        .into_any_element()
    }

    fn render_picker(&mut self, picker: Picker, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let d = self.derive(&picker, cx);
        let home = picker.info.home.clone();
        let focused = self.path.read(cx).focus_handle(cx).is_focused(window);
        let ghost = match (&d.suggestion, focused && self.caret_at_end(cx)) {
            (Some(s), true) => ghost_text(&d.split.prefix, &s.name),
            _ => String::new(),
        };
        let parent = path_complete::parent_path(&d.current);
        let can_parent = parent != d.current;
        // Workspace non vide : le dossier peut aussi s'y ajouter (AC-1.2).
        let can_add = picker.mode == OpenMode::Replace
            && cx.try_global::<WorkspaceHandle>().is_some_and(|h| !h.0.read(cx).folders.is_empty());
        let entity = cx.entity().downgrade();

        // Champ et ses boutons.
        let field = div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .h(px(32.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .bg(t.fills().field)
            .border_1()
            .border_color(t.hairline)
            .text_role(typography::CODE_INLINE, cx)
            .key_context("RemotePicker")
            .capture_action(cx.listener(Self::on_up))
            .capture_action(cx.listener(Self::on_down))
            .capture_action(cx.listener(Self::on_tab))
            .capture_action(cx.listener(Self::on_right))
            .capture_action(cx.listener(Self::on_enter))
            .child(inser_ui::field::bare_input(&self.path, typography::CODE_INLINE, cx))
            .when(!ghost.is_empty(), |f| {
                // Suggestion en texte fantôme, alignée sur la saisie (même police, même retrait).
                f.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(8.0))
                        .right(px(8.0))
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(div().text_color(gpui_kit::transparent_black()).child(d.input.clone()))
                        .child(div().text_color(t.fg_faint).child(ghost.clone())),
                )
            });
        let icon_button = |id: &'static str, icon: Lucide, tip: String, enabled: bool| {
            div()
                .id(id)
                // Bouton sans texte : son nom accessible est le texte de son info-bulle.
                .role(gpui_kit::Role::Button)
                .aria_label(tip.clone())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(32.0))
                .rounded(px(6.0))
                .text_color(if enabled { t.fg_muted } else { t.fg_faint })
                .when(enabled, |b| b.cursor_pointer().hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)))
                .tooltip(ui::tooltip(tip))
                .child(Icon::new(icon).with_size(px(15.0)))
        };
        let up = {
            let entity = entity.clone();
            let parent = parent.clone();
            icon_button("picker-parent", Lucide::ArrowUp, tr("Parent folder", "Dossier parent").into(), can_parent).when(can_parent, |b| {
                b.on_click(move |_, window, cx| {
                    if let Some(e) = entity.upgrade() {
                        e.update(cx, |this, cx| this.go(&parent, window, cx));
                    }
                })
            })
        };
        let house = {
            let entity = entity.clone();
            let home = home.clone();
            icon_button("picker-home", Lucide::House, tr_format!("Home folder ({home})", "Dossier personnel ({home})"), true).on_click(move |_, window, cx| {
                if let Some(e) = entity.upgrade() {
                    e.update(cx, |this, cx| this.go(&home, window, cx));
                }
            })
        };

        // Liste des sous-dossiers.
        // Le message et son nom accessible (son texte).
        let plain = |text: &'static str| (SharedString::from(text), text.into_any_element());
        let message: Option<(SharedString, AnyElement)> = if picker.error.is_some() {
            None
        } else if !d.listed {
            Some(plain(tr("Loading folder…", "Lecture du dossier…")))
        } else if picker.entries.is_empty() {
            Some(plain(tr("No subfolders.", "Aucun sous-dossier.")))
        } else if d.matches.is_empty() {
            let start = tr("No folder starts with “", "Aucun dossier ne commence par « ");
            let end = tr("”.", " ».");
            Some((
                format!("{start}{}{end}", d.split.prefix).into(),
                div().flex().child(start).child(mono(d.split.prefix.clone(), cx)).child(end).into_any_element(),
            ))
        } else {
            None
        };
        let prefix = d.split.prefix.clone();
        let rows: Vec<AnyElement> = if picker.error.is_some() || message.is_some() {
            Vec::new()
        } else {
            d.matches
                .iter()
                .enumerate()
                .map(|(i, entry)| {
                    let entity = entity.clone();
                    let path = entry.path.clone();
                    let active = self.active == Some(i);
                    let (bold, rest) = if !prefix.is_empty() && entry.name.to_lowercase().starts_with(&prefix.to_lowercase()) {
                        let cut = entry.name.char_indices().nth(prefix.chars().count()).map(|(b, _)| b).unwrap_or(entry.name.len());
                        (entry.name[..cut].to_string(), entry.name[cut..].to_string())
                    } else {
                        (String::new(), entry.name.clone())
                    };
                    div()
                        .id(SharedString::from(format!("picker-row-{}", entry.path)))
                        .role(gpui_kit::Role::Button)
                        .aria_label(entry.name.clone())
                        .aria_description(entry.path.clone())
                        .aria_selected(active)
                        .mx(px(4.0))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(8.0))
                        .h(px(ROW))
                        .px(px(6.0))
                        .rounded(px(6.0))
                        .text_role(typography::SIDEBAR_ROW, cx)
                        .text_color(t.fg)
                        .map(|r| if active { r.bg(t.selection) } else { r.hover(move |s| s.bg(t.chrome_hover)) })
                        .tooltip(ui::tooltip(entry.path.clone()))
                        .on_click(move |_, window, cx| {
                            if let Some(e) = entity.upgrade() {
                                e.update(cx, |this, cx| this.go(&path, window, cx));
                            }
                        })
                        .child(div().flex_none().text_color(t.ft_folder).child(Icon::new(Lucide::Folder).with_size(px(14.0))))
                        .child(
                            div()
                                .flex()
                                .min_w_0()
                                .truncate()
                                .when(!bold.is_empty(), |r| r.child(div().font_weight(FontWeight::SEMIBOLD).child(bold)))
                                .child(rest),
                        )
                        .into_any_element()
                })
                .collect()
        };
        let list = div()
            .id("picker-list")
            .mx(px(12.0))
            .flex_none()
            .h(px(ROW * 10.0 + 8.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(t.hairline)
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.list_scroll)
            .when_some(picker.error.clone(), |l, e| {
                l.child(div().id("picker-error").role(gpui_kit::Role::Label).aria_label(e.clone()).px(px(10.0)).py(px(6.0)).text_color(t.danger).child(e))
            })
            .when_some(message, |l, (label, m)| {
                l.child(div().id("picker-message").role(gpui_kit::Role::Label).aria_label(label).px(px(10.0)).py(px(6.0)).text_color(t.fg_muted).child(m))
            })
            .children(rows);

        let footer: AnyElement = match &d.chosen {
            Some(c) => div()
                .flex()
                .min_w_0()
                .child(tr("Selected folder:\u{a0}", "Dossier choisi :\u{a0}"))
                .child(div().font_family(FONT_MONO).truncate().child(c.clone()))
                .into_any_element(),
            None if picker.error.is_some() || d.listed => {
                tr(
                    "No folder selected. Complete the path or choose a folder from the list.",
                    "Aucun dossier choisi : complétez le chemin ou choisissez un dossier dans la liste.",
                ).into_any_element()
            }
            None => tr("Loading folder…", "Lecture du dossier…").into_any_element(),
        };
        let name = d.chosen.as_deref().map(|c| {
            let n = path_complete::base_name(c);
            if n.is_empty() { "/".to_string() } else { n }
        });
        let primary_label = match (picker.mode, &name) {
            (OpenMode::Add, Some(n)) => tr_format!("Add “{n}”", "Ajouter « {n} »"),
            (OpenMode::Add, None) => tr("Add", "Ajouter").into(),
            (OpenMode::Replace, Some(n)) => tr_format!("Open “{n}”", "Ouvrir « {n} »"),
            (OpenMode::Replace, None) => tr("Open", "Ouvrir").into(),
        };
        let none = d.chosen.is_none();
        let mut buttons = vec![secondary_button("picker-cancel", tr("Cancel", "Annuler"), false, cx, |_, _, cx| {
            with_remote(cx, |r, cx| r.close_picker(cx))
        })];
        if can_add {
            let chosen = d.chosen.clone();
            buttons.push(secondary_button("picker-add", tr("Add to workspace", "Ajouter au workspace"), none, cx, move |_, _, cx| {
                if let Some(c) = chosen.clone() {
                    with_remote(cx, |r, cx| r.open_folder(c, Some(OpenMode::Add), cx));
                }
            }));
        }
        let chosen = d.chosen.clone();
        buttons.push(primary_button("picker-open", primary_label, none, cx, move |_, _, cx| {
            if let Some(c) = chosen.clone() {
                with_remote(cx, |r, cx| r.open_folder(c, None, cx));
            }
        }));

        dialog_layout(
            modal_header(Lucide::Folder, t.fg_muted.into(), tr_format!("Open a folder on {}", "Ouvrir un dossier sur {}", picker.label), cx),
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(4.0))
                        .px(px(12.0))
                        .pt(px(12.0))
                        .pb(px(8.0))
                        .child(field)
                        .child(up)
                        .child(house),
                )
                .child(list)
                .child(div().px(px(16.0)).pt(px(10.0)).text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_faint).truncate().child(footer))
                .child(actions(buttons)),
            cx,
        )
        .into_any_element()
    }
}

/// Le titre est localisé, le détail reste le diagnostic d'origine. Le type d'erreur seul
/// décide du pictogramme d'alerte et de la disponibilité du bouton de reprise.
fn error_header(error: &ConnectError) -> (&'static str, bool, bool) {
    match error {
        ConnectError::Unreachable { .. } => (tr("Host unreachable", "Hôte injoignable"), false, true),
        ConnectError::Timeout { .. } => (tr("Connection timed out", "Délai dépassé"), false, true),
        ConnectError::HostKeyMismatch { .. } => (
            tr("Host key mismatch. Connection refused", "Clé d'hôte différente : connexion refusée"),
            true,
            false,
        ),
        ConnectError::AuthFailed { .. } => (tr("Authentication failed", "Authentification refusée"), false, true),
        ConnectError::Unsupported { .. } => (tr("Unsupported configuration", "Configuration non prise en charge"), false, false),
        ConnectError::Other { .. } => (tr("Could not connect", "Connexion impossible"), false, true),
    }
}

/// État dérivé du sélecteur.
struct Derived {
    input: String,
    split: path_complete::SplitInput,
    current: String,
    listed: bool,
    matches: Vec<Candidate>,
    candidates: Vec<Candidate>,
    highlighted: Option<Candidate>,
    exact: Option<Candidate>,
    suggestion: Option<Candidate>,
    chosen: Option<String>,
}

impl Render for DialogContent {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (flow, picker) = {
            let r = RemoteHandle::get(cx).read(cx);
            (r.flow.clone(), r.picker.clone())
        };
        let t = *cx.tokens();
        let body = match (flow, picker) {
            (Some(flow), _) => self.render_flow(flow, window, cx),
            (None, Some(picker)) => self.render_picker(picker, window, cx),
            (None, None) => div().into_any_element(),
        };
        div()
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .text_role(typography::BODY, cx)
            .text_color(t.fg)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::i18n::{Language, with_language};

    #[test]
    fn le_type_d_erreur_pilote_le_dialogue_dans_les_deux_langues() {
        let changed = ConnectError::HostKeyMismatch {
            message: "Message de la machine distante".into(),
            fingerprint: String::new(),
            known_hosts: String::new(),
            line: 1,
        };
        let timeout = ConnectError::Timeout { message: "timeout".into() };
        assert_eq!(error_header(&changed), ("Host key mismatch. Connection refused", true, false));
        assert_eq!(error_header(&timeout), ("Connection timed out", false, true));
        assert_eq!(changed.message(), "Message de la machine distante");
        with_language(Language::French, || {
            assert_eq!(error_header(&changed), ("Clé d'hôte différente : connexion refusée", true, false));
            assert_eq!(error_header(&timeout), ("Délai dépassé", false, true));
            assert_eq!(timeout.message(), "timeout");
        });
    }
}
