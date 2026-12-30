//! « Autre copie d'Inser » (US44, US45, US48) : ouvrir ou fermer l'accès, inviter,
//! voir et retirer chaque appareil et chaque lien ; puis rejoindre un hôte, suivre ses fils, répondre
//! une fois à une demande, envoyer un message, et lire un fil partagé.
//!
//! L'état et les gestes sont dans [`Nearby`]. Cette vue dit partout la même portée : ce seul utilisateur,
//! sur cet ordinateur ou par un accès SSH qu'il a déjà ([`link::reach`]). Aucun retrait ne part sans confirmation, aucun code ne
//! s'affiche deux fois.

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, ElementId, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use inser_agents::nearby::{Nearby, Note, Place, called, opened_text, remaining};
use inser_agents::now_ms;
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::settings_ui::{Button, Confirm, CopyLine, Tone, group, row, section, toggle_named};
use inser_core::harness::attachment::live::Act;
use inser_core::harness::attachment::link::host::{DeviceRow, Overview, answering, reading, sending};
use inser_core::harness::attachment::link::{self, keys::short};
use inser_core::harness::attachment::pairing::InvitationState;
use inser_core::harness::attachment::{ClientKind, Decision, DeviceState, Operation};
use inser_core::harness::guest::State;
use inser_core::harness::guest::thread::Summary;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::typography::{self, Typography as _};

use super::super::providers::Fields;
use super::attachment::{device_state, moment};
use super::service::Level;
use crate::controls::segmented;

mod device;
#[cfg(test)]
mod tests;

const HOUR_MS: i64 = 3_600_000;
const WEEK_MS: i64 = 7 * 24 * HOUR_MS;
/// La page finit de se charger au-dessus de la liste demandée : elle est tenue en vue pendant ce temps.
const SETTLING: Duration = Duration::from_millis(1500);

/// Un retrait qui attend sa confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Asking {
    Device(String),
    All,
    Share(String),
    Forget(String),
}

/// Ce que la prochaine copie associée pourra faire, du moins au plus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Right {
    Read,
    Answer,
    Send,
}

impl Right {
    /// Les niveaux que l'hôte permet maintenant.
    fn offered(offered: &[Operation]) -> Vec<Right> {
        let has = |op| offered.contains(&op);
        [(Right::Read, true), (Right::Answer, has(Operation::DecisionOnce)), (Right::Send, has(Operation::TurnSend))]
            .into_iter()
            .filter_map(|(right, offered)| offered.then_some(right))
            .collect()
    }

    fn label(self, answers: bool) -> &'static str {
        match self {
            Self::Read => tr("Read", "Lire"),
            Self::Answer => tr("Read and answer once", "Lire et répondre une fois"),
            Self::Send if answers => tr("Read, answer and send", "Lire, répondre et envoyer"),
            Self::Send => tr("Read and send", "Lire et envoyer"),
        }
    }

    /// Envoyer comprend répondre, quand l'hôte offre les deux.
    fn operations(self, offered: &[Operation]) -> BTreeSet<Operation> {
        let mut operations = match self {
            Self::Read => return reading(),
            Self::Answer => return answering(),
            Self::Send => sending(),
        };
        if offered.contains(&Operation::DecisionOnce) {
            operations.extend(answering());
        }
        operations
    }
}

pub(crate) struct NearbyView {
    nearby: Entity<Nearby>,
    fields: Fields,
    /// Le message en préparation pour chaque fil suivi.
    composers: HashMap<(String, String), device::Composer>,
    /// Le défilement de chaque fil ouvert, et combien de lignes il montrait.
    scrolls: HashMap<(String, String), (ScrollHandle, usize)>,
    projects: BTreeSet<String>,
    right: Right,
    /// Pour qui sera le prochain code. Un iPhone n'est proposé que porte ouverte.
    client: ClientKind,
    /// La durée choisie ici ; sans choix, celle que propose [`NearbyView::duration`].
    duration: Option<i64>,
    asking: Option<Asking>,
    /// Le code à coller vient d'un autre ordinateur.
    elsewhere: bool,
    /// Depuis quand la liste des appareils est amenée sous les yeux.
    revealing: Option<Instant>,
    _nearby: Subscription,
}

/// L'état de l'accès en une phrase.
fn access_line(open: bool, overview: Option<&Overview>) -> (String, Level) {
    match overview.and_then(|o| o.unserved).filter(|_| open) {
        _ if !open => (tr("Closed. Nothing is listening.", "Fermé. Rien n’est à l’écoute.").into(), Level::Muted),
        Some(reason) => (reason.explain().into(), Level::Warn),
        None => (
            tr(
                "Open, restarts included, until you close it.",
                "Ouvert, relances comprises, jusqu’à ce que tu le fermes.",
            )
            .into(),
            Level::Ok,
        ),
    }
}

/// Un appareil associé : s'il est connecté, ce qu'il peut faire, sinon quand il a lu pour la dernière fois.
fn device_text(device: &DeviceRow, overview: &Overview, now: i64) -> (String, Level) {
    let (state, level) = device_state(device.view.state);
    let projects: Vec<&str> = device
        .view
        .projects
        .iter()
        .map(|id| overview.projects.iter().find(|p| p.id == *id).map_or_else(|| short(id), |p| p.label.as_str()))
        .collect();
    let can = |op| device.view.operations.contains(&op);
    let right = match (can(Operation::DecisionOnce), can(Operation::TurnSend)) {
        (true, true) => tr("read, answer once and send messages", "lire, répondre une fois et envoyer des messages"),
        (false, true) => tr("read and send messages", "lire et envoyer des messages"),
        (true, false) => tr("read and answer once", "lire et répondre une fois"),
        (false, false) => tr("read only", "lecture seule"),
    };
    let state = if device.connected { tr("Connected", "Connecté") } else { state };
    let mut line = tr_format!("{} · {} · projects: {}", "{} · {} · projets : {}", state, right, projects.join(", "));
    if device.view.state == DeviceState::Active {
        line.push_str(&format!(" · {}", remaining(device.view.expires_at_ms, now)));
    }
    if !device.connected {
        line.push_str(&tr_format!(" · last read: {}", " · dernière lecture : {}", moment(device.last_seen_ms, now)));
    }
    (line, level)
}

/// Le retrait est-il déjà connu de l'appareil ?
fn receipt_text(device: &DeviceRow, now: i64) -> Option<String> {
    let rights = device.rights.as_ref()?;
    Some(match rights.applied_at_ms {
        Some(at) => tr_format!("{} · seen by the device: {}", "{} · vu par l’appareil : {}", rights.kind.label(), moment(Some(at), now)),
        None => tr_format!("{} · not seen by the device yet", "{} · pas encore vu par l’appareil", rights.kind.label()),
    })
}

fn share_text(share: &Summary, now: i64) -> (String, Level) {
    let opened = opened_text(share.opened);
    match share.state {
        State::Active => (
            tr_format!(
                "Read only, up to turn {} · {} · {}",
                "Lecture seule, jusqu’au tour {} · {} · {}",
                share.last_turn,
                remaining(share.expires_ms, now),
                opened
            ),
            Level::Ok,
        ),
        state => (format!("{} · {opened}", state.label()), Level::Muted),
    }
}

fn act_text(act: &Act, from: &str) -> String {
    let what = match act {
        Act::Decision(order) if order.decision == Decision::Allow => tr("an approval", "un accord"),
        Act::Decision(_) => tr("a denial", "un refus"),
        Act::Message(_) => tr("a message", "un message"),
    };
    tr_format!(
        "The harness did not confirm {} sent by {}. It was not sent again. Read the thread, then say what happened.",
        "Le harness n’a pas confirmé {} envoyé par {}. Rien n’a été renvoyé. Relis le fil, puis dis ce qui s’est passé.",
        what,
        from
    )
}

fn id(prefix: &str, key: &str) -> ElementId {
    ElementId::Name(format!("nearby-{prefix}-{key}").into())
}

impl NearbyView {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let nearby = Nearby::global(cx);
        Self::of(nearby, cx)
    }

    fn of(nearby: Entity<Nearby>, cx: &mut Context<Self>) -> Self {
        nearby.update(cx, |n, cx| n.refresh(cx));
        let observe = cx.observe(&nearby, |_, _, cx| cx.notify());
        Self {
            nearby,
            fields: Fields::new(),
            projects: BTreeSet::new(),
            composers: HashMap::new(),
            scrolls: HashMap::new(),
            right: Right::Read,
            client: ClientKind::Desktop,
            duration: None,
            asking: None,
            elsewhere: false,
            revealing: None,
            _nearby: observe,
        }
    }

    /// Un iPhone garde une copie de ses fils, effacée avec son accès : une heure la viderait sans cesse.
    fn duration(&self, client: ClientKind) -> i64 {
        self.duration.unwrap_or(if client == ClientKind::Mobile { WEEK_MS } else { HOUR_MS })
    }

    fn act(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Nearby, &mut Context<Nearby>)) {
        self.nearby.update(cx, f);
    }

    fn ask(&mut self, asking: Asking, cx: &mut Context<Self>) {
        self.asking = Some(asking);
        cx.notify();
    }

    /// Une phrase d'état, lue par un lecteur d'écran.
    fn line(&self, id: impl Into<ElementId>, text: impl Into<String>, level: Level, cx: &Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let text: String = text.into();
        div()
            .id(id)
            .role(Role::Status)
            .aria_label(text.clone())
            .mt(px(4.0))
            .text_role(typography::DESCRIPTION, cx)
            .text_color(match level {
                Level::Muted => t.fg_muted,
                Level::Ok => t.fg_soft,
                Level::Warn => t.diag_warning,
                Level::Error => t.diag_error,
            })
            .child(text)
            .test_support()
            .into_any_element()
    }

    /// Une phrase seule sur sa rangée : elle prend la largeur et passe à la ligne.
    fn alone(&self, line: AnyElement) -> AnyElement {
        row().child(div().min_w_0().flex_1().child(line)).into_any_element()
    }

    fn note(&self, id: &'static str, note: Note, cx: &Context<Self>) -> AnyElement {
        self.line(id, note.text, if note.error { Level::Error } else { Level::Ok }, cx)
    }

    fn titled(&self, title: impl Into<String>, lines: Vec<AnyElement>, cx: &Context<Self>) -> gpui_kit::Div {
        let t = *cx.tokens();
        div().min_w(px(180.0)).flex_1().child(div().text_color(t.fg).child(title.into())).children(lines)
    }

    /// Le nom d'un appareil, son identifiant à côté, et une pastille bleue tant qu'il est connecté.
    fn device_title(&self, device: &DeviceRow, cx: &Context<Self>) -> gpui_kit::Div {
        let t = *cx.tokens();
        let name = device.name.clone().unwrap_or_else(|| match device.view.client {
            ClientKind::Mobile => "iPhone".into(),
            _ => tr("Copy of Inser", "Copie d’Inser").into(),
        });
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .when(device.connected, |d| d.child(div().flex_none().size(px(6.0)).rounded_full().bg(inser_agents_ui::theme::live_blue(cx))))
            .child(div().min_w_0().truncate().text_color(t.fg).child(name))
            .child(div().flex_none().text_color(t.fg_muted).child(short(&device.view.device).to_owned()))
    }

    /// La confirmation d'un retrait, à la place de la ligne visée.
    fn confirm(&self, message: String, action: &'static str, cx: &Context<Self>, run: impl Fn(&mut Nearby, &mut Context<Nearby>) + 'static) -> AnyElement {
        let view = cx.entity().downgrade();
        let cancel = view.clone();
        div()
            .p(px(8.0))
            .child(
                Confirm::new("nearby-confirm", message, action)
                    .on_cancel(move |_, cx| {
                        let _ = cancel.update(cx, |v, cx| {
                            v.asking = None;
                            cx.notify();
                        });
                    })
                    .on_confirm(move |_, _, cx| {
                        let _ = view.update(cx, |v, cx| {
                            v.asking = None;
                            v.act(cx, &run);
                            cx.notify();
                        });
                    }),
            )
            .into_any_element()
    }

    // ---------- hôte ----------

    fn host_rows(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (open, busy, overview, invited, note) = {
            let n = self.nearby.read(cx);
            (n.is_open(), n.is_busy("host"), n.overview.clone(), n.invited.clone(), n.note_at(Place::Host).cloned())
        };
        let (state, level) = access_line(open, overview.as_ref());
        // Fermer reste permis : une règle ne retient que l'ouverture.
        let lock = AgentsStore::global(cx).read(cx).remote_lock().filter(|_| !open);
        let (label, name) = if open {
            (tr("Close access", "Fermer l’accès"), tr("Close access and cut open readings", "Fermer l’accès et couper les lectures"))
        } else {
            (tr("Open access", "Ouvrir l’accès"), tr("Open access to this computer", "Ouvrir l’accès à cet ordinateur"))
        };
        let door = overview.as_ref().and_then(|o| o.door);
        let mut lines = vec![self.line("nearby-reach", link::reach(door.is_some()), Level::Muted, cx), self.line("nearby-state", state, level, cx)];
        lines.extend(note.map(|note| self.note("nearby-note", note, cx)));
        if let Some(fault) = overview.as_ref().and_then(|o| o.fault.clone()) {
            lines.push(self.line("nearby-fault", fault, Level::Error, cx));
        }
        let mut rows = vec![
            row()
                .flex_wrap()
                .child(self.titled(tr("Let another copy of Inser follow this one", "Laisser une autre copie d’Inser suivre celle-ci"), lines, cx))
                .child(
                    Button::new("nearby-access")
                        .locked(lock)
                        .tone(if open { Tone::Warn } else { Tone::Raised })
                        .name(name)
                        .label(label)
                        .disabled(busy)
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.asking = None;
                            v.act(cx, |n, cx| if open { n.close(cx) } else { n.open(cx) });
                        })),
                )
                .into_any_element(),
        ];
        let Some(overview) = overview else { return rows };
        if open {
            self.invite_rows(&overview, invited.as_deref().map(|i| i.code.to_string()), &mut rows, cx);
        }
        self.kept_rows(&overview, open, &mut rows, cx);
        // En dernier : un outil de développement ne s'intercale pas dans le parcours au clavier.
        #[cfg(debug_assertions)]
        if open {
            rows.push(self.door_row(door, cx));
        }
        rows
    }

    /// La porte d'un iPhone simulé : un geste à part, visible seulement dans une construction de développement.
    #[cfg(debug_assertions)]
    fn door_row(&self, door: Option<u16>, cx: &mut Context<Self>) -> AnyElement {
        let open = door.is_some();
        let state = match door {
            Some(port) => self.line(
                "nearby-door-state",
                tr_format!(
                    "Open on 127.0.0.1:{port}, restarts included. This Mac only, development builds only.",
                    "Ouverte sur 127.0.0.1:{port}, relances comprises. Ce Mac seulement, en développement seulement."
                ),
                Level::Ok,
                cx,
            ),
            None => self.line(
                "nearby-door-state",
                tr(
                    "Closed. No port. The iPhone app in the simulator needs it to reach this Inser.",
                    "Fermée. Aucun port. L’app iPhone du simulateur en a besoin pour joindre cet Inser.",
                ),
                Level::Muted,
                cx,
            ),
        };
        let (label, name) = if open {
            (tr("Close", "Fermer"), tr("Close the port of the simulated iPhone", "Fermer le port de l’iPhone simulé"))
        } else {
            (tr("Open a local port", "Ouvrir un port local"), tr("Open a local port for the simulated iPhone", "Ouvrir un port local pour l’iPhone simulé"))
        };
        row()
            .flex_wrap()
            .child(self.titled(tr("Simulated iPhone on this Mac", "iPhone simulé sur ce Mac"), vec![state], cx))
            .child(
                Button::new("nearby-door")
                    .tone(if open { Tone::Warn } else { Tone::Raised })
                    .name(name)
                    .label(label)
                    .disabled(self.nearby.read(cx).is_busy("door"))
                    .on_click(cx.listener(move |v, _, _, cx| v.act(cx, |n, cx| n.set_door(!open, cx)))),
            )
            .into_any_element()
    }

    fn invite_rows(&mut self, overview: &Overview, code: Option<String>, rows: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let t = *cx.tokens();
        if let Some(code) = code {
            let invited = self.nearby.read(cx).invited.clone();
            let phone = invited.is_some_and(|i| i.view.destination.client == ClientKind::Mobile);
            let help = if phone {
                tr(
                    "In the Inser app of the simulator, choose “Pair a Mac”, then “Paste a code”. The code works once, for 15 minutes, and is not shown again.",
                    "Dans l’app Inser du simulateur, choisis « Associer un Mac », puis « Coller un code ». Le code sert une fois, pendant 15 minutes, et ne sera plus affiché.",
                )
            } else {
                tr(
                    "Paste this code in the other copy of Inser, under “Follow another copy of Inser”. On another computer, also give its SSH access to this one. The code works once, for 15 minutes, and is not shown again.",
                    "Colle ce code dans l’autre copie d’Inser, sous « Suivre une autre copie d’Inser ». Sur un autre ordinateur, indique aussi son accès SSH vers celui-ci. Le code sert une fois, pendant 15 minutes, et ne sera plus affiché.",
                )
            };
            rows.push(
                div()
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(self.line("nearby-code-help", help, Level::Ok, cx))
                    .child(
                        div()
                            .id("nearby-code")
                            .role(Role::Label)
                            .aria_label(code.clone())
                            .child(CopyLine::new("nearby-code-line", code, tr("Copy the pairing code", "Copier le code d’association")))
                            .test_support(),
                    )
                    .child(div().child(
                        Button::new("nearby-code-hide")
                            .tone(Tone::Ghost)
                            .label(tr("Hide the code", "Cacher le code"))
                            .on_click(cx.listener(|v, _, _, cx| v.act(cx, |n, cx| n.hide_code(cx)))),
                    ))
                    .into_any_element(),
            );
            return;
        }
        if overview.unserved.is_some() {
            return;
        }
        if overview.projects.is_empty() {
            let none = tr("Add a project first: access is given project by project.", "Ajoute d’abord un projet : l’accès se donne projet par projet.");
            rows.push(self.alone(self.line("nearby-no-project", none, Level::Muted, cx)));
            return;
        }
        self.projects.retain(|id| overview.projects.iter().any(|p| p.id == *id));
        for project in &overview.projects {
            let (key, label) = (project.id.clone(), project.label.clone());
            let name = tr_format!("Give access to {}", "Donner accès à {}", label);
            rows.push(
                row()
                    .child(div().flex_1().min_w_0().text_color(t.fg_soft).child(label))
                    .child(toggle_named(
                        id("project", &key),
                        name,
                        self.projects.contains(&key),
                        false,
                        None,
                        {
                            let view = cx.entity().downgrade();
                            move |on, _, cx| {
                                let _ = view.update(cx, |v, cx| {
                                    if on { v.projects.insert(key.clone()) } else { v.projects.remove(&key) };
                                    cx.notify();
                                });
                            }
                        },
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        // Le choix reste celui du propriétaire si la porte se referme un instant : il n'a simplement pas cours.
        let client = if overview.door.is_some() { self.client } else { ClientKind::Desktop };
        if overview.door.is_some() {
            let view = cx.entity().downgrade();
            let clients = vec![
                (ClientKind::Desktop, tr("Another copy of Inser", "Une autre copie d’Inser").into()),
                (ClientKind::Mobile, tr("The simulated iPhone", "L’iPhone simulé").into()),
            ];
            let choice = segmented("nearby-client", &self.client, clients, move |client, _, cx| {
                let _ = view.update(cx, |v, cx| {
                    v.client = client;
                    cx.notify();
                });
            }, cx);
            rows.push(row().child(div().flex_1().min_w_0().text_color(t.fg_soft).child(tr("Code for", "Code pour"))).child(choice).into_any_element());
        }
        let offered = Right::offered(&overview.offered);
        let (can_answer, can_send) = (offered.contains(&Right::Answer), offered.contains(&Right::Send));
        // Un niveau que l'hôte ne permet plus se rabat sur le plus haut qu'il permet en dessous.
        self.right = offered.iter().copied().filter(|r| *r <= self.right).max().unwrap_or(Right::Read);
        let view = cx.entity().downgrade();
        let rights = offered.iter().map(|r| (*r, r.label(can_answer).into())).collect();
        let rights = segmented("nearby-right", &self.right, rights, move |right, _, cx| {
            let _ = view.update(cx, |v, cx| {
                v.right = right;
                cx.notify();
            });
        }, cx);
        let view = cx.entity().downgrade();
        let durations = [
            (HOUR_MS, tr("1 hour", "1 heure")),
            (24 * HOUR_MS, tr("1 day", "1 jour")),
            (WEEK_MS, tr("7 days", "7 jours")),
        ];
        let duration = segmented("nearby-duration", &self.duration(client), durations.map(|(v, l)| (v, l.into())).into(), move |ms, _, cx| {
            let _ = view.update(cx, |v, cx| {
                v.duration = Some(ms);
                cx.notify();
            });
        }, cx);
        let waiting = self.nearby.read(cx).is_busy("invite");
        let can = overview.offered.clone();
        rows.push(
            row()
                .flex_wrap()
                .child(rights)
                .child(duration)
                .child(div().flex_1())
                .child(
                    Button::new("nearby-invite")
                        .tone(Tone::Raised)
                        .label(tr("Create a code", "Créer un code"))
                        .description(tr("Choose at least one project.", "Choisis au moins un projet."))
                        .disabled(waiting || self.projects.is_empty())
                        .on_click(cx.listener(move |v, _, _, cx| {
                            let operations = v.right.operations(&can);
                            let (projects, duration) = (v.projects.clone(), v.duration(client));
                            v.act(cx, |n, cx| n.invite(client, projects, operations, duration, cx));
                        })),
                )
                .into_any_element(),
        );
        if !can_answer {
            let why = tr(
                "Answering is not offered: this harness does not let Inser read a whole request, or this window only views its profile.",
                "Répondre n’est pas proposé : ce harness ne permet pas de lire une demande en entier, ou cette fenêtre consulte seulement son profil.",
            );
            rows.push(self.alone(self.line("nearby-no-answer", why, Level::Muted, cx)));
        }
        if self.right == Right::Send {
            let what = tr(
                "A message makes the agent of this computer work in that session, with its permission mode and its account.",
                "Un message fait travailler l’agent de cet ordinateur dans la session, avec son mode d’autorisation et son compte.",
            );
            rows.push(self.alone(self.line("nearby-send-help", what, Level::Warn, cx)));
        } else if !can_send {
            let why = tr(
                "Sending messages is not offered: this harness is too old to tie a message to the turn it follows, or this window only views its profile.",
                "Envoyer des messages n’est pas proposé : ce harness est trop ancien pour lier un message au tour qu’il suit, ou cette fenêtre consulte seulement son profil.",
            );
            rows.push(self.alone(self.line("nearby-no-send", why, Level::Muted, cx)));
        }
    }

    /// Ce qui a déjà été donné : décisions et messages à vérifier, appareils, invitations et liens.
    fn kept_rows(&mut self, overview: &Overview, open: bool, rows: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let now = now_ms();
        // Demandée depuis la fenêtre, la liste s'amène sous les yeux par son premier appareil connecté.
        if self.nearby.update(cx, |n, _| n.take_devices_asked()) {
            self.revealing = Some(Instant::now());
        }
        self.revealing = self.revealing.filter(|since| since.elapsed() < SETTLING);
        let reveal = self.revealing.map(|_| overview.devices.iter().position(|d| d.connected).unwrap_or(0));
        for act in &overview.uncertain {
            let key = format!("{}-{}", act.device(), act.key());
            let settle = |applied: bool| {
                let (device, key) = (act.device().to_owned(), act.key().to_owned());
                cx.listener(move |v: &mut Self, _, _, cx| v.act(cx, |n, cx| n.settle(&device, &key, applied, cx)))
            };
            let (taken, not_taken) = (settle(true), settle(false));
            let (title, yes, no) = match act {
                Act::Decision(_) => (
                    tr("Answer to check", "Réponse à vérifier"),
                    tr("It was taken", "Elle a été prise"),
                    tr("It was not", "Elle ne l’a pas été"),
                ),
                Act::Message(_) => (
                    tr("Message to check", "Message à vérifier"),
                    tr("It was taken", "Il a été pris"),
                    tr("It was not", "Il ne l’a pas été"),
                ),
            };
            rows.push(
                row()
                    .flex_wrap()
                    .child(self.titled(title, vec![self.line(id("uncertain", &key), act_text(act, &self.nearby.read(cx).called(act.device())), Level::Warn, cx)], cx))
                    .child(Button::new(id("taken", &key)).label(yes).on_click(taken))
                    .child(Button::new(id("not-taken", &key)).tone(Tone::Ghost).label(no).on_click(not_taken))
                    .into_any_element(),
            );
        }
        for (i, device) in overview.devices.iter().enumerate() {
            let key = device.view.device.clone();
            if self.asking == Some(Asking::Device(key.clone())) {
                let message = tr_format!(
                    "Remove {}? What it is reading stops now and its copy is cleared. What it already showed or copied cannot be taken back.",
                    "Retirer {} ? Sa lecture s’arrête tout de suite et sa copie est effacée. Ce qu’il a déjà montré ou copié ne peut pas être repris.",
                    called(device.name.as_deref(), &key)
                );
                rows.push(self.confirm(message, tr("Remove", "Retirer"), cx, move |n, cx| n.revoke(&key, cx)));
                continue;
            }
            let (text, level) = device_text(device, overview, now);
            let mut lines = vec![self.line(id("device", &key), text, level, cx)];
            lines.extend(receipt_text(device, now).map(|t| self.line(id("receipt", &key), t, Level::Muted, cx)));
            if device.alerts > 0 {
                let text = tr_format!(
                    "Notifications prepared, never sent: {}. They hold no title, path or text.",
                    "Notifications préparées, jamais envoyées : {}. Elles ne contiennent ni titre, ni chemin, ni texte.",
                    device.alerts
                );
                lines.push(self.line(id("alerts", &key), text, Level::Muted, cx));
            }
            let named = called(device.name.as_deref(), &key);
            let remove = (device.view.state == DeviceState::Active).then(|| {
                Button::new(id("remove", &key))
                    .tone(Tone::Warn)
                    .name(tr_format!("Remove {}", "Retirer {}", named))
                    .label(tr("Remove", "Retirer"))
                    .on_click(cx.listener(move |v, _, _, cx| v.ask(Asking::Device(key.clone()), cx)))
            });
            let told = div().min_w(px(180.0)).flex_1().child(self.device_title(device, cx)).children(lines);
            rows.push(row().flex_wrap().when(reveal == Some(i), |d| d.relative().child(crate::reveal::here(px(160.0)))).child(told).children(remove).into_any_element());
        }
        for invitation in overview.invitations.iter().filter(|i| i.state == InvitationState::Pending) {
            let key = invitation.id.clone();
            let left = remaining(invitation.expires_at_ms, now);
            let text = match invitation.destination.client {
                ClientKind::Mobile => tr_format!("Waiting for the iPhone · {left}", "En attente de l’iPhone · {left}"),
                _ => tr_format!("Waiting for the other copy · {left}", "En attente de l’autre copie · {left}"),
            };
            rows.push(
                row()
                    .flex_wrap()
                    .child(self.titled(tr("Pairing code", "Code d’association"), vec![self.line(id("invitation", &key), text, Level::Muted, cx)], cx))
                    .child(
                        Button::new(id("cancel", &key))
                            .tone(Tone::Ghost)
                            .label(tr("Cancel the code", "Annuler le code"))
                            .on_click(cx.listener(move |v, _, _, cx| v.act(cx, |n, cx| n.cancel_invitation(&key, cx)))),
                    )
                    .into_any_element(),
            );
        }
        for share in &overview.shares {
            let key = share.id.clone();
            if self.asking == Some(Asking::Share(key.clone())) {
                let message = tr_format!(
                    "Revoke the link to “{}”? Reading stops now and the shared copy is erased here.",
                    "Révoquer le lien vers « {} » ? La lecture s’arrête tout de suite et la copie partagée est effacée ici.",
                    share.title
                );
                rows.push(self.confirm(message, tr("Revoke", "Révoquer"), cx, move |n, cx| n.revoke_share(&key, cx)));
                continue;
            }
            let (text, level) = share_text(share, now);
            let title = tr_format!("Shared thread: {}", "Fil partagé : {}", share.title);
            let revoke = (share.state == State::Active).then(|| {
                Button::new(id("unshare", &key))
                    .tone(Tone::Warn)
                    .name(tr_format!("Revoke the link to {}", "Révoquer le lien vers {}", share.title))
                    .label(tr("Revoke", "Révoquer"))
                    .on_click(cx.listener(move |v, _, _, cx| v.ask(Asking::Share(key.clone()), cx)))
            });
            rows.push(row().flex_wrap().child(self.titled(title, vec![self.line(id("share", &share.id), text, level, cx)], cx)).children(revoke).into_any_element());
        }
        let active = overview.devices.iter().filter(|d| d.view.state == DeviceState::Active).count();
        if self.asking == Some(Asking::All) {
            let message = tr(
                "Remove every paired copy and every pending code? Links to shared threads stay.",
                "Retirer toutes les copies associées et tous les codes en attente ? Les liens vers des fils partagés restent.",
            );
            rows.push(self.confirm(message.into(), tr("Remove all", "Tout retirer"), cx, |n, cx| n.revoke_all(cx)));
        } else if active > 1 {
            rows.push(
                row()
                    .child(div().flex_1())
                    .child(
                        Button::new("nearby-remove-all")
                            .tone(Tone::Ghost)
                            .label(tr("Remove every copy", "Retirer toutes les copies"))
                            .on_click(cx.listener(|v, _, _, cx| v.ask(Asking::All, cx))),
                    )
                    .into_any_element(),
            );
        }
        if !open && (active > 0 || overview.shares.iter().any(|s| s.state == State::Active)) {
            let text = tr(
                "These rights are kept but serve nothing while access is closed.",
                "Ces droits sont gardés, mais ne servent rien tant que l’accès est fermé.",
            );
            rows.push(self.alone(self.line("nearby-idle", text, Level::Muted, cx)));
        }
    }
}

impl Render for NearbyView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let host = self.host_rows(cx);
        let device = self.device_rows(window, cx);
        let reader = self.reader_rows(window, cx);
        div()
            // La molette l'emporte tout de suite.
            .on_scroll(cx.listener(|v, _, _, _| v.revealing = None))
            .child(section(
                "agents-application-nearby",
                tr("Another copy of Inser", "Autre copie d’Inser"),
                None,
                false,
                group(host, cx),
                cx,
            ))
            .child(section(
                "agents-application-follow",
                tr("Follow another copy of Inser", "Suivre une autre copie d’Inser"),
                None,
                false,
                group(device, cx),
                cx,
            ))
            .child(section(
                "agents-application-reader",
                tr("Read a shared thread", "Lire un fil partagé"),
                None,
                false,
                group(reader, cx),
                cx,
            ))
    }
}
