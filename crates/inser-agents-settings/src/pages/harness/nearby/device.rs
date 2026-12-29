//! Le côté appareil et le lecteur : hôtes rejoints, fil suivi, demande à trancher, message à envoyer,
//! lien ouvert.

use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::AppContext as _;
use gpui_kit::prelude::FluentBuilder as _;
use inser_agents::nearby::{Reading, RemoteHost};
use inser_agents_ui::widgets::settings_ui::{field, selectable};
use inser_core::harness::attachment::client::LinkState;
use inser_core::harness::attachment::{Event, RequestView};
use inser_core::harness::mobile::RequestState;

use super::super::attachment::{host_line, uncertain_line};
use super::*;

const CODE: &str = "code";
const SSH: &str = "ssh";
const LINK: &str = "link";

/// Le message en préparation pour un fil. Il reste là tant que l'hôte ne l'a pas pris.
pub(super) struct Composer {
    field: Entity<TextareaState>,
    /// Les messages déjà pris quand ce texte a été commencé.
    delivered: u64,
    _events: Subscription,
}

impl Composer {
    pub(super) fn text(&self, cx: &gpui_kit::App) -> String {
        self.field.read(cx).value().to_string()
    }
}

/// Ce qu'une ligne du fil montre : qui parle, ou ce qui s'est passé.
fn event_label(event: &Event) -> Option<&'static str> {
    Some(match event.kind.as_str() {
        // Les deux copies sont au même utilisateur, où que le message ait été écrit.
        "message.user" => tr("You", "Toi"),
        "message" => tr("Agent", "Agent"),
        "tool" => tr("Tool", "Outil"),
        // Le détail reste sur l'hôte : il peut citer son installation.
        "turn.failed" => tr("Turn failed · see the host for details", "Échec du tour · détail sur l’hôte"),
        "turn.stopped" => tr("Turn stopped", "Tour arrêté"),
        "limit.reached" => tr("Usage limit reached", "Limite d’usage atteinte"),
        "request.opened" => tr("Request opened", "Demande ouverte"),
        "request.revised" => tr("Request changed", "Demande modifiée"),
        "request.resolved" => tr("Request answered", "Demande tranchée"),
        "request.expired" => tr("Request ended without an answer", "Demande finie sans réponse"),
        // Un tour qui commence se lit déjà dans le message qui l'ouvre.
        _ => return None,
    })
}

/// L'agent de cette session travaille ou attend une réponse : aucun message ne part.
fn working(state: &str) -> bool {
    matches!(state, "starting" | "running" | "waiting")
}

/// Pourquoi rien ne s'écrit d'ici, si c'est déjà su.
fn send_blocker(host: &RemoteHost) -> Option<&'static str> {
    let welcome = host.remote.welcome()?;
    if welcome.allows(Operation::TurnSend) {
        return None;
    }
    Some(if welcome.offered.contains(&Operation::TurnSend) {
        tr(
            "This copy may read, not write here. The host can create a code that allows sending.",
            "Cette copie peut lire, pas écrire ici. L’hôte peut créer un code qui permet d’envoyer.",
        )
    } else {
        tr(
            "The harness of this host does not take messages from another copy. Update it on the host.",
            "Le harness de cet hôte ne prend pas de message d’une autre copie. Mets-le à jour sur l’hôte.",
        )
    })
}

/// Pourquoi une demande ne se tranche pas d'ici, si c'est déjà su.
fn answer_blocker(host: &RemoteHost, view: &RequestView) -> Option<String> {
    if host.remote.uncertain().is_some() {
        return Some(inser_core::harness::attachment::client::Blocked::Uncertain.explain());
    }
    if !host.remote.can(Operation::DecisionOnce) {
        return Some(tr("This copy may read, not answer.", "Cette copie peut lire, pas répondre.").into());
    }
    if view.diff.truncated {
        return Some(tr("Too long to show in full here. Answer it on the host.", "Trop long pour être montré en entier ici. Réponds sur l’hôte.").into());
    }
    (view.state != RequestState::Open).then(|| tr("This request is closed.", "Cette demande est close.").into())
}

impl NearbyView {
    fn edited(&mut self, key: &str, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::PressEnter { .. } => self.submit(key, window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        }
    }

    /// Le code et le lien portent un secret : le champ est vidé dès l'envoi. L'accès SSH, non : il
    /// resservira, et un échec se corrige sans le ressaisir.
    fn submit(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Entrée dans l'accès SSH associe, si le code est déjà collé.
        let key = if key == SSH { CODE } else { key };
        let busy = self.nearby.read(cx).is_busy(if key == CODE { "join" } else { "read" });
        if busy || !self.ready(key, cx) {
            return;
        }
        let ssh = (key == CODE && self.elsewhere).then(|| self.fields.value(SSH, cx));
        if let Some(ssh) = &ssh
            && !self.nearby.update(cx, |n, cx| n.accepts_ssh(ssh, cx))
        {
            return;
        }
        let Some(text) = self.fields.take(key, true, window, cx) else { return };
        self.act(cx, |n, cx| if key == CODE { n.join(&text, ssh.as_deref(), cx) } else { n.read(&text, cx) });
    }

    /// Tout ce que l'envoi demande est saisi.
    fn ready(&self, key: &str, cx: &Context<Self>) -> bool {
        self.fields.filled(key, true, cx) && (key != CODE || !self.elsewhere || self.fields.filled(SSH, true, cx))
    }

    /// Où est l'autre copie : ici, ou sur un ordinateur que l'utilisateur joint déjà par SSH.
    fn where_rows(&mut self, rows: &mut Vec<AnyElement>, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let places = vec![
            (false, tr("This computer", "Cet ordinateur").into()),
            (true, tr("Another computer", "Un autre ordinateur").into()),
        ];
        let choice = segmented("nearby-where", &self.elsewhere, places, move |elsewhere, _, cx| {
            let _ = view.update(cx, |v, cx| {
                v.elsewhere = elsewhere;
                cx.notify();
            });
        }, cx);
        let title = tr("Where is the other copy?", "Où est l’autre copie ?");
        rows.push(row().flex_wrap().child(self.titled(title, Vec::new(), cx)).child(choice).into_any_element());
        if !self.elsewhere {
            return;
        }
        let placeholder = tr("SSH alias or user@host", "Alias SSH ou compte@hôte");
        let input = self.fields.get(SSH, None, false, |s| s.placeholder(placeholder), Self::edited, window, cx);
        let help = tr(
            "Inser goes through the SSH access you already have: the host key must be known and sign-in must work without a password. It opens no port and changes nothing in your SSH settings. Over there, open access and create a code. On a Mac, Remote Login must be on.",
            "Inser passe par l’accès SSH que tu as déjà : la clé de l’hôte doit être connue et la connexion se faire sans mot de passe. Il n’ouvre aucun port et ne change rien à ta configuration SSH. Là-bas, ouvre l’accès et crée un code. Sur un Mac, « Session à distance » doit être active.",
        );
        rows.push(
            div()
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(field(&input, window, cx).id(id("paste", SSH)).role(Role::Group).aria_label(placeholder).test_support())
                .child(self.line("nearby-ssh-help", help, Level::Muted, cx))
                .into_any_element(),
        );
    }

    fn paste_row(&mut self, key: &'static str, placeholder: &'static str, action: &'static str, busy: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let input = self.fields.get(key, None, false, |s| s.placeholder(placeholder), Self::edited, window, cx);
        row()
            .flex_wrap()
            .child(field(&input, window, cx).id(id("paste", key)).role(Role::Group).aria_label(placeholder).flex_1().min_w(px(180.0)).test_support())
            .child(
                Button::new(id("submit", key))
                    .tone(Tone::Raised)
                    .label(action)
                    .disabled(busy || !self.ready(key, cx))
                    .on_click(cx.listener(move |v, _, window, cx| v.submit(key, window, cx))),
            )
            .into_any_element()
    }

    pub(super) fn device_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (hosts, joining, busy, note) = {
            let n = self.nearby.read(cx);
            (n.hosts.clone(), n.joining.clone(), n.is_busy("join"), n.note_at(Place::Device).cloned())
        };
        let mut rows = Vec::new();
        if let Some(label) = joining {
            let text = tr_format!(
                "Pairing with {} may or may not have happened. Nothing was sent again.",
                "L’association avec {} a peut-être eu lieu. Rien n’a été renvoyé.",
                label
            );
            rows.push(
                row()
                    .flex_wrap()
                    .child(self.titled(tr("Pairing to check", "Association à vérifier"), vec![self.line("nearby-joining", text, Level::Warn, cx)], cx))
                    .child(
                        Button::new("nearby-joining-check")
                            .label(tr("Check with the host", "Vérifier auprès de l’hôte"))
                            .disabled(busy)
                            .on_click(cx.listener(|v, _, _, cx| v.act(cx, |n, cx| n.resume_join(cx)))),
                    )
                    .into_any_element(),
            );
        } else {
            self.where_rows(&mut rows, window, cx);
            let placeholder = tr("Pairing code from the other copy", "Code d’association de l’autre copie");
            rows.push(self.paste_row(CODE, placeholder, tr("Pair", "Associer"), busy, window, cx));
        }
        if let Some(note) = note {
            rows.push(self.alone(self.note("nearby-device-note", note, cx)));
        }
        // Un message en préparation survit à une coupure et à un fil refermé, pas à l'oubli de son hôte.
        self.composers.retain(|(id, _), _| hosts.iter().any(|h| h.remote.host_id() == id));
        self.scrolls.retain(|(id, session), _| {
            hosts.iter().any(|h| h.remote.host_id() == id && h.thread.as_deref() == Some(session))
        });
        for host in &hosts {
            self.host_card(host, &mut rows, window, cx);
        }
        rows
    }

    fn host_card(&mut self, host: &RemoteHost, rows: &mut Vec<AnyElement>, window: &mut Window, cx: &mut Context<Self>) {
        let remote = &host.remote;
        let key = remote.host_id().to_owned();
        let name = host.name();
        let title = format!("{name} · {}", short(&key));
        if self.asking == Some(Asking::Forget(key.clone())) {
            let message = tr_format!(
                "Forget {} here? Its owner still sees this copy until they remove it.",
                "Oublier {} ici ? Son propriétaire voit encore cette copie jusqu’à ce qu’il la retire.",
                title
            );
            rows.push(self.confirm(message, tr("Forget", "Oublier"), cx, move |n, cx| n.forget(&key, cx)));
            return;
        }
        let (state, level) = host_line(remote);
        let mut lines = vec![self.line(id("host", &key), state, level, cx)];
        if let Some(trouble) = host.trouble.filter(|_| remote.state() == LinkState::Offline) {
            lines.push(self.line(id("trouble", &key), trouble.explain(), Level::Warn, cx));
        }
        if let Some(reason) = host.unserved.filter(|_| remote.state() == LinkState::Online) {
            lines.push(self.line(id("unserved", &key), reason.explain(), Level::Warn, cx));
        }
        lines.extend(uncertain_line(remote).map(|text| self.line(id("doubt", &key), text, Level::Warn, cx)));
        let n = self.nearby.read(cx);
        let (reading_now, deciding) = (n.is_busy(&format!("sync:{key}")), n.is_busy("decide"));
        let on = |f: fn(&mut Nearby, &str, &mut Context<Nearby>)| {
            let key = key.clone();
            cx.listener(move |v: &mut Self, _, _, cx| v.act(cx, |n, cx| f(n, &key, cx)))
        };
        let (again, receipt, checked) = (on(|n, h, cx| n.sync(h, cx)), on(|n, h, cx| n.reconcile(h, cx)), on(|n, h, cx| n.verified(h, cx)));
        let mut actions = row().flex_wrap().child(self.titled(title, lines, cx));
        if remote.uncertain().is_some() {
            actions = actions
                .child(Button::new(id("reconcile", &key)).label(tr("Check the receipt", "Vérifier le reçu")).disabled(deciding).on_click(receipt))
                .child(
                    Button::new(id("verified", &key))
                        .tone(Tone::Ghost)
                        .label(tr("I checked on the host", "J’ai vérifié sur l’hôte"))
                        .on_click(checked),
                );
        }
        let forget = key.clone();
        rows.push(
            actions
                .child(
                    Button::new(id("read", &key))
                        .name(tr_format!("Read {} again", "Relire {}", name))
                        .label(tr("Read again", "Relire"))
                        .disabled(reading_now || remote.state().closed())
                        .on_click(again),
                )
                .child(
                    Button::new(id("forget", &key))
                        .tone(Tone::Ghost)
                        .name(tr_format!("Forget {}", "Oublier {}", name))
                        .label(tr("Forget", "Oublier"))
                        .on_click(cx.listener(move |v, _, _, cx| v.ask(Asking::Forget(forget.clone()), cx))),
                )
                .into_any_element(),
        );
        for session in remote.sessions() {
            let shown = host.thread.as_deref() == Some(session.session_id.as_str());
            let mut text = format!("{} · {}", session.project_label, state_label(&session.state));
            if session.active_requests > 0 {
                text.push_str(&tr_format!(" · waiting for an answer: {}", " · réponses attendues : {}", session.active_requests));
            }
            let level = if session.active_requests > 0 { Level::Warn } else { Level::Muted };
            let session_key = format!("{key}-{}", session.session_id);
            let (h, s) = (key.clone(), session.session_id.clone());
            rows.push(
                row()
                    .pl(px(28.0))
                    .child(self.titled(session.title.clone(), vec![self.line(id("session", &session_key), text, level, cx)], cx))
                    .child(
                        Button::new(id("thread", &session_key))
                            .tone(Tone::Ghost)
                            .name(if shown {
                                tr_format!("Close the thread {}", "Fermer le fil {}", session.title)
                            } else {
                                tr_format!("Read the thread {}", "Lire le fil {}", session.title)
                            })
                            .label(if shown { tr("Close", "Fermer") } else { tr("Read", "Lire") })
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.act(cx, |n, cx| n.show_thread(&h, (!shown).then_some(s.as_str()), cx));
                            })),
                    )
                    .into_any_element(),
            );
            if shown {
                self.thread_rows(host, &session.session_id, working(&session.state), rows, window, cx);
            }
        }
        // L'accès est fini ou la session n'est plus servie : le texte jamais parti se recopie encore.
        let unsent = self.composers.iter().filter(|((id, session), _)| {
            *id == key && !remote.sessions().iter().any(|s| s.session_id == *session)
        });
        for ((_, session), composer) in unsent {
            let text = composer.text(cx);
            if !text.trim().is_empty() {
                let title = tr("Message never sent", "Message jamais parti");
                let shown = selectable(id("unsent-text", session), &text, cx);
                let shown = div()
                    .id(id("unsent", session))
                    .role(Role::Label)
                    .aria_label(tr_format!("{}: {}", "{} : {}", title, text))
                    .child(shown)
                    .test_support()
                    .into_any_element();
                rows.push(row().pl(px(28.0)).child(self.titled(title, vec![shown], cx)).into_any_element());
            }
        }
    }

    fn thread_rows(
        &mut self,
        host: &RemoteHost,
        session: &str,
        working: bool,
        rows: &mut Vec<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(timeline) = host.remote.timeline(session) else {
            rows.push(self.alone(self.line("nearby-thread-reading", tr("Reading…", "Lecture…"), Level::Muted, cx)));
            return;
        };
        let said: Vec<(String, String)> = timeline
            .events()
            .iter()
            .filter_map(|e| Some((event_label(e)?.to_owned(), e.text.clone().unwrap_or_default())))
            .collect();
        let scroll = self.follow_bottom(host, session, said.len());
        rows.push(self.transcript("thread", tr("Followed thread", "Fil suivi"), &said, Some(&scroll), cx));
        for view in &host.requests {
            self.request_card(host, view, rows, cx);
        }
        let row = match send_blocker(host) {
            Some(why) => self.alone(self.line("nearby-send-blocked", why, Level::Muted, cx)),
            None => self.composer(host, session, working, window, cx),
        };
        rows.push(row);
    }

    /// De quoi écrire à la suite du fil montré. Entrée envoie, Maj + Entrée va à la ligne.
    fn composer(&mut self, host: &RemoteHost, session: &str, working: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let key = (host.remote.host_id().to_owned(), session.to_owned());
        let name = tr_format!("Message for this thread, on {}", "Message pour ce fil, sur {}", host.name());
        let (delivered, busy) = {
            let n = self.nearby.read(cx);
            (n.delivered(&key.0, &key.1), n.is_busy("decide"))
        };
        let composer = self.composers.entry(key.clone()).or_insert_with(|| {
            let placeholder = tr("Write a message…", "Écrire un message…");
            let field = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 6).submit_on_enter(true).placeholder(placeholder));
            let target = key.clone();
            let events = cx.subscribe_in(&field, window, move |v: &mut Self, _, event: &InputEvent, _, cx| match event {
                InputEvent::PressEnter { shift: false, .. } => v.send_message(&target, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            });
            Composer { field, delivered, _events: events }
        });
        if composer.delivered != delivered {
            // L'hôte a pris ce message : le champ est libre pour le suivant.
            composer.delivered = delivered;
            composer.field.update(cx, |s, cx| s.set_value("", window, cx));
        }
        let (field, held) = (composer.field.clone(), busy || host.remote.uncertain().is_some());
        let empty = field.read(cx).value().trim().is_empty();
        let area = Textarea::new(&field).appearance(false).w_full().disabled(held);
        let area = inser_ui::field::flush_textarea(area, typography::INPUT, cx);
        let wait = (working && !empty).then(|| {
            let why = tr("The agent is still working. Send once it is done.", "L’agent travaille encore. Envoie quand il aura fini.");
            self.line(id("wait", &format!("{}-{}", key.0, key.1)), why, Level::Muted, cx)
        });
        row()
            .flex_wrap()
            .child(
                div()
                    .id(id("compose", &format!("{}-{}", key.0, key.1)))
                    .role(Role::Group)
                    .aria_label(name)
                    .flex_1()
                    .min_w(px(180.0))
                    .rounded(px(6.0))
                    .bg(t.fills().field)
                    .px(px(10.0))
                    .py(px(4.0))
                    .text_color(t.fg)
                    // Entrée a déjà envoyé, ou rien ne peut partir : elle n'ajoute pas de ligne.
                    .on_key_down(|event, _, cx| {
                        if event.keystroke.key == "enter" && !event.keystroke.modifiers.shift {
                            cx.stop_propagation();
                        }
                    })
                    .child(area)
                    .children(wait)
                    .test_support(),
            )
            .child(
                Button::new(id("send", &format!("{}-{}", key.0, key.1)))
                    .tone(Tone::Raised)
                    .label(tr("Send", "Envoyer"))
                    .description(if working {
                        tr("The agent is still working.", "L’agent travaille encore.")
                    } else {
                        tr("Sent once, after the last turn shown here.", "Envoyé une fois, à la suite du dernier tour montré ici.")
                    })
                    .disabled(held || working || empty || !host.remote.can(Operation::TurnSend))
                    .on_click(cx.listener(move |v, _, _, cx| v.send_message(&key, cx))),
            )
            .into_any_element()
    }

    /// Envoie le message en préparation. Le texte reste dans son champ jusqu'à ce que l'hôte l'ait pris.
    fn send_message(&mut self, key: &(String, String), cx: &mut Context<Self>) {
        let Some(text) = self.composers.get(key).map(|c| c.text(cx)) else { return };
        let ready = {
            let n = self.nearby.read(cx);
            let session = |h: &RemoteHost| h.remote.sessions().iter().any(|s| s.session_id == key.1 && !working(&s.state));
            !n.is_busy("decide") && n.host(&key.0).is_some_and(|h| h.remote.can(Operation::TurnSend) && session(h))
        };
        if ready && !text.trim().is_empty() {
            self.act(cx, |n, cx| n.send(&key.0, &key.1, text.trim_end().to_owned(), cx));
        }
    }

    /// Le fil s'ouvre sur ses derniers messages et suit les nouveaux, sauf si on est remonté lire.
    fn follow_bottom(&mut self, host: &RemoteHost, session: &str, lines: usize) -> ScrollHandle {
        let key = (host.remote.host_id().to_owned(), session.to_owned());
        let opened = !self.scrolls.contains_key(&key);
        let (scroll, shown) = self.scrolls.entry(key).or_default();
        let at_bottom = -scroll.offset().y >= scroll.max_offset().y - px(24.0);
        if opened || (*shown != lines && at_bottom) {
            scroll.scroll_to_bottom();
        }
        *shown = lines;
        scroll.clone()
    }

    /// Des messages en texte, dans une zone qui défile et se sélectionne.
    fn transcript(
        &self,
        prefix: &str,
        name: &'static str,
        said: &[(String, String)],
        scroll: Option<&ScrollHandle>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let t = *cx.tokens();
        div()
            .id(id(prefix, "body"))
            .role(Role::List)
            .aria_label(name)
            .max_h(px(360.0))
            .overflow_y_scroll()
            .when_some(scroll, |d, scroll| d.track_scroll(scroll))
            .px(px(28.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .children(said.iter().enumerate().map(|(i, (who, text))| {
                let label = if text.is_empty() { who.clone() } else { tr_format!("{}: {}", "{} : {}", who, text) };
                div()
                    .id(id(prefix, &i.to_string()))
                    .role(Role::ListItem)
                    .aria_label(label)
                    .child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(who.clone()))
                    .when(!text.is_empty(), |d| {
                        d.child(div().text_color(t.fg_soft).child(selectable(id(prefix, &format!("text-{i}")), text, cx)))
                    })
                    .test_support()
            }))
            .into_any_element()
    }

    fn request_card(&self, host: &RemoteHost, view: &RequestView, rows: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let t = *cx.tokens();
        let key = view.request_id.clone();
        let blocker = answer_blocker(host, view);
        let busy = self.nearby.read(cx).is_busy("decide");
        let decide = |decision: Decision| {
            let (host, view) = (host.remote.host_id().to_owned(), view.clone());
            cx.listener(move |v: &mut Self, _, _, cx| v.act(cx, |n, cx| n.decide(&host, &view, decision, cx)))
        };
        let (allow, deny) = (decide(Decision::Allow), decide(Decision::Deny));
        let where_ = tr_format!("On {} · turn {}", "Sur {} · tour {}", host.name(), view.turn);
        rows.push(
            div()
                .id(id("request", &key))
                .role(Role::Group)
                .aria_label(tr_format!("Request: {}", "Demande : {}", view.summary))
                .px(px(28.0))
                .py(px(12.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(div().text_color(t.fg).child(format!("{} · {}", view.effect, view.summary)))
                .child(self.line(id("where", &key), where_, Level::Muted, cx))
                .child(
                    div()
                        .id(id("detail", &key))
                        .role(Role::Label)
                        .aria_label(view.diff.lines.join("\n"))
                        .max_h(px(240.0))
                        .overflow_y_scroll()
                        .rounded(px(6.0))
                        .bg(t.panel)
                        .p(px(10.0))
                        .text_role(typography::CODE_INLINE, cx)
                        .text_color(t.fg_soft)
                        .child(selectable(id("detail-text", &key), &view.diff.lines.join("\n"), cx))
                        .test_support(),
                )
                .children(blocker.as_ref().map(|why| self.line(id("blocked", &key), why.clone(), Level::Warn, cx)))
                .when(blocker.is_none() && view.deny_only, |d| {
                    let why = tr(
                        "Approve this one on the host: it commits a folder, a project or a secret of that computer. You can deny it here.",
                        "À approuver sur l’hôte : l’accord engage un dossier, un projet ou un secret de cet ordinateur. Tu peux la refuser d’ici.",
                    );
                    d.child(self.line(id("deny-only", &key), why, Level::Warn, cx))
                })
                .when(blocker.is_none(), |d| {
                    d.child(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .when(!view.deny_only, |d| {
                                d.child(
                                    Button::new(id("allow", &key))
                                        .tone(Tone::Raised)
                                        .label(tr("Approve once", "Approuver une fois"))
                                        .disabled(busy)
                                        .on_click(allow),
                                )
                            })
                            .child(Button::new(id("deny", &key)).label(tr("Deny", "Refuser")).disabled(busy).on_click(deny)),
                    )
                })
                .into_any_element(),
        );
    }

    // ---------- lecteur ----------

    pub(super) fn reader_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (reading, busy, note) = {
            let n = self.nearby.read(cx);
            (n.reading.clone(), n.is_busy("read"), n.note_at(Place::Reader).cloned())
        };
        let placeholder = tr("Link to a shared thread (inser-local://thread/…)", "Lien vers un fil partagé (inser-local://thread/…)");
        let mut rows = vec![self.paste_row(LINK, placeholder, tr("Open the link", "Ouvrir le lien"), busy, window, cx)];
        if let Some(note) = note {
            rows.push(self.alone(self.note("nearby-reader-note", note, cx)));
        }
        let Some(reading) = reading else {
            let help = tr(
                "A link opens one thread, frozen when it was shared, on this computer only. To create one, use “Share this thread…” in a session’s menu.",
                "Un lien ouvre un seul fil, figé au moment du partage, sur cet ordinateur seulement. Pour en créer un, choisis « Partager ce fil… » dans le menu d’une session.",
            );
            rows.push(self.alone(self.line("nearby-reader-help", help, Level::Muted, cx)));
            return rows;
        };
        self.shared_rows(&reading, busy, &mut rows, cx);
        rows
    }

    fn shared_rows(&self, reading: &Reading, busy: bool, rows: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let (title, line) = match (&reading.cover, &reading.ended) {
            (_, Some(reason)) => (tr("Shared thread", "Fil partagé").to_owned(), self.line("nearby-reader-ended", reason.clone(), Level::Error, cx)),
            (Some(cover), None) => {
                let text = tr_format!(
                    "Read only, up to turn {} · {}",
                    "Lecture seule, jusqu’au tour {} · {}",
                    cover.last_turn,
                    remaining(cover.expires_ms, now_ms())
                );
                (cover.title.clone(), self.line("nearby-reader-cover", text, Level::Ok, cx))
            }
            (None, None) => (tr("Shared thread", "Fil partagé").to_owned(), self.line("nearby-reader-wait", tr("Reading…", "Lecture…"), Level::Muted, cx)),
        };
        rows.push(
            row()
                .flex_wrap()
                .child(self.titled(title, vec![line], cx))
                .child(
                    Button::new("nearby-reader-close")
                        .tone(Tone::Ghost)
                        .label(tr("Close the shared thread", "Fermer le fil partagé"))
                        .on_click(cx.listener(|v, _, _, cx| v.act(cx, |n, cx| n.stop_reading(cx)))),
                )
                .into_any_element(),
        );
        if reading.pages.is_empty() {
            return;
        }
        let said: Vec<(String, String)> = reading
            .pages
            .iter()
            .flat_map(|p| &p.messages)
            .map(|m| (m.author.reader_label().to_owned(), m.text.clone()))
            .collect();
        rows.push(self.transcript("shared", tr("Shared thread, read only", "Fil partagé, lecture seule"), &said, None, cx));
        if reading.more() {
            rows.push(
                row()
                    .child(
                        Button::new("nearby-reader-more")
                            .label(tr("Read more", "Lire la suite"))
                            .disabled(busy)
                            .on_click(cx.listener(|v, _, _, cx| v.act(cx, |n, cx| n.read_more(cx)))),
                    )
                    .into_any_element(),
            );
        }
    }
}

fn state_label(state: &str) -> &'static str {
    match state {
        "starting" => tr("starting", "démarrage"),
        "running" => tr("working", "en cours"),
        "waiting" => tr("waiting for an answer", "attend une réponse"),
        "idle" => tr("ready", "prêt"),
        "failed" => tr("failed", "en échec"),
        "closed" => tr("closed", "fermé"),
        _ => tr("unknown state", "état inconnu"),
    }
}
