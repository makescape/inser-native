//! US44 · T233 · « Hôtes Agents distants » : les hôtes rattachés et leur état, la dernière
//! synchronisation, la portée accordée, l'effet incertain, puis les appareils associés à un hôte
//! et leur révocation.
//!
//! Cette version ne sert aucun transport `inser.attach/1` : la section dit pourquoi et ne propose
//! aucune action. Le banc de recette hors ligne (`--features automation`,
//! `INSER_ATTACH_RECIPE=us44`) remplit la même vue avec deux hôtes synthétiques homonymes et
//! permet de relire, couper le lien, répondre sur l'hôte et révoquer, sans réseau.
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use inser_agents_ui::widgets::settings_ui::{Button, Tone, row};
use inser_core::harness::attachment::client::{LinkState, Remote};
use inser_core::harness::attachment::{Bench, Decision, DeviceState, DeviceView, availability};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::typography::{self, Typography as _};

use super::super::providers::Fields;
use super::HarnessPage;
use super::service::Level;
use gpui_kit::{Window, component::input::InputEvent};
use inser_agents::store::RemoteWork;
use inser_agents_ui::widgets::settings_ui::field;

/// L'introduction de la section : ce que fait le rattachement, et s'il est servi.
pub fn intro(recipe: bool) -> (String, Level) {
    if recipe {
        return (
            tr(
                "Offline recipe: two synthetic hosts, no network. Messages and decisions only reach the host named on each line.",
                "Recette hors ligne : deux hôtes synthétiques, aucun réseau. Messages et décisions n'atteignent que l'hôte nommé sur chaque ligne.",
            )
            .into(),
            Level::Warn,
        );
    }
    match availability() {
        Ok(()) => (
            tr("No remote host attached.", "Aucun hôte distant rattaché.").into(),
            Level::Muted,
        ),
        Err(reason) => (reason, Level::Muted),
    }
}

pub fn state_level(state: LinkState) -> Level {
    match state {
        LinkState::Online => Level::Ok,
        LinkState::Unknown
        | LinkState::Pending
        | LinkState::Offline
        | LinkState::Incompatible
        | LinkState::Unavailable => Level::Warn,
        LinkState::Unpaired | LinkState::Expired | LinkState::Revoked => Level::Error,
    }
}

/// Le nom permanent d'un hôte : libellé et identifiant stable, jamais le libellé seul.
pub fn host_name(remote: &Remote) -> String {
    format!("{} · {}", remote.label(), remote.host_id())
}

/// L'état et la dernière synchronisation, même hors ligne.
pub fn host_line(remote: &Remote) -> (String, Level) {
    let mut line = tr_format!(
        "{} · last sync: {}",
        "{} · dernière synchronisation : {}",
        remote.state().label(),
        moment(remote.last_sync_ms(), now_ms())
    );
    if (remote.state().closed() || remote.state() == LinkState::Incompatible) && let Some(code) = remote.last_code() {
        line = format!("{line}. {}", code.explain());
    }
    (line, state_level(remote.state()))
}

/// Projets et opérations accordés à cet appareil sur cet hôte, d'après la dernière lecture.
pub fn scope_line(remote: &Remote) -> Option<String> {
    let welcome = remote.welcome()?;
    let operations: Vec<&str> = welcome.operations.iter().map(|o| o.label()).collect();
    Some(tr_format!(
        "Projects: {} · Allowed: {}",
        "Projets : {} · Autorisé : {}",
        welcome.projects.join(", "),
        operations.join(", ")
    ))
}

pub fn uncertain_line(remote: &Remote) -> Option<String> {
    remote.uncertain().map(|p| {
        tr_format!(
            "One action ({}) may or may not have reached {}. It was not resent; check its receipt first.",
            "Une action ({}) a peut-être atteint {}. Elle n'a pas été renvoyée ; vérifie d'abord son reçu.",
            p.operation.label(),
            remote.host_id()
        )
    })
}

pub fn device_state(state: DeviceState) -> (&'static str, Level) {
    match state {
        DeviceState::Active => (tr("Active", "Actif"), Level::Ok),
        DeviceState::Expired => (tr("Expired", "Expiré"), Level::Warn),
        DeviceState::Revoked => (tr("Revoked", "Retiré"), Level::Error),
        DeviceState::Stale => (
            tr("Granted by a previous owner", "Accordé par un ancien propriétaire"),
            Level::Muted,
        ),
    }
}

/// Un appareil associé à un hôte, vu par son propriétaire.
pub fn device_line(device: &DeviceView) -> (String, Level) {
    let (state, level) = device_state(device.state);
    let operations: Vec<&str> = device.operations.iter().map(|o| o.label()).collect();
    (
        tr_format!(
            "{} · {} · {} · until {} · projects: {} · {}",
            "{} · {} · {} · jusqu'au {} · projets : {} · {}",
            device.client.label(),
            state,
            device.account,
            moment(Some(device.expires_at_ms), now_ms()),
            device.projects.join(", "),
            operations.join(", ")
        ),
        level,
    )
}

/// Une heure passée ou à venir, à l'heure de ce poste : « 14:30 », ou « mar. 2 déc., 14:30 » un autre
/// jour.
pub fn moment(at_ms: Option<i64>, now_ms: i64) -> String {
    let said = at_ms.map(|at| inser_agents::usage::clock_label(at, now_ms)).filter(|t| !t.is_empty());
    said.unwrap_or_else(|| tr("never", "jamais").into())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Ce que la section garde : le banc de recette s'il est demandé, la dernière note.
pub struct AttachmentState {
    trial: Option<(Bench, RemoteWork)>,
    fields: Fields,
    offline: std::collections::BTreeSet<String>,
    pub note: Option<(String, Level)>,
}

impl Default for AttachmentState {
    fn default() -> Self {
        let trial = Bench::open(now_ms()).map(|mut bench| {
            let mut work = RemoteWork::new(bench.desktop());
            for host in ["host-a", "host-b"] {
                work.sync(bench.transport(), host, &["ses-1"], now_ms())
                    .expect("hôte de recette local");
            }
            (bench, work)
        });
        Self {
            trial,
            fields: Fields::new(),
            offline: Default::default(),
            note: None,
        }
    }
}

impl HarnessPage {
    fn attach_edited(&mut self, host: &str, ev: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Change => {
                let Some((_, work)) = self.attachment.trial.as_mut() else {
                    return;
                };
                work.edit(host, "ses-1", &self.attachment.fields.value(host, cx), now_ms());
                cx.notify();
            }
            InputEvent::PressEnter { .. } => self.attach_send(host, window, cx),
            _ => (),
        }
    }

    fn attach_send(&mut self, host: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((bench, work)) = self.attachment.trial.as_mut() else {
            return;
        };
        let text = self.attachment.fields.value(host, cx);
        // Le dernier événement de frappe peut précéder le traitement de Change.
        if text.trim().is_empty() {
            return;
        }
        work.edit(host, "ses-1", &text, now_ms());
        match work.send(bench.transport(), host, "ses-1", now_ms()) {
            Ok(receipt) => {
                self.attachment.fields.drop_field(host, window, cx);
                self.attach_sync(host, cx);
                if self.attachment.note.is_none() {
                    self.attachment.note = Some((
                        tr_format!(
                            "Message received on {} at turn {}.",
                            "Message reçu sur {} au tour {}.",
                            host,
                            receipt.turn
                        ),
                        Level::Ok,
                    ));
                }
            }
            Err(blocked) => self.attachment.note = Some((format!("{host} · {}", blocked.explain()), Level::Warn)),
        }
        cx.notify();
    }

    fn attach_sync(&mut self, host: &str, cx: &mut Context<Self>) {
        let Some((bench, work)) = self.attachment.trial.as_mut() else {
            return;
        };
        self.attachment.note = match work.sync(bench.transport(), host, &["ses-1"], now_ms()) {
            Ok(()) => None,
            Err(code) => Some((tr_format!("{}: {}", "{} : {}", host, code.explain()), Level::Warn)),
        };
        cx.notify();
    }

    fn attach_toggle(&mut self, host: &str, cx: &mut Context<Self>) {
        let Some((bench, _)) = self.attachment.trial.as_mut() else {
            return;
        };
        let online = self.attachment.offline.remove(host);
        if !online {
            self.attachment.offline.insert(host.to_owned());
        }
        bench.set_online(host, online);
        self.attach_sync(host, cx);
    }

    fn attach_resolve(&mut self, host: &str, cx: &mut Context<Self>) {
        let Some((bench, _)) = self.attachment.trial.as_mut() else {
            return;
        };
        let done = bench.resolve_on_host(host, "req-1", Decision::Deny);
        self.attachment.note = Some(if done {
            (
                tr_format!("Request answered on {}.", "Demande traitée sur {}.", host),
                Level::Ok,
            )
        } else {
            (
                tr_format!("No open request on {}.", "Aucune demande ouverte sur {}.", host),
                Level::Muted,
            )
        });
        cx.notify();
    }

    fn attach_revoke(&mut self, host: &str, device: &str, cx: &mut Context<Self>) {
        let Some((bench, _)) = self.attachment.trial.as_mut() else {
            return;
        };
        if bench.revoke(host, device) {
            self.attachment.note = Some((
                tr_format!(
                    "{} can no longer reach {}.",
                    "{} ne peut plus joindre {}.",
                    device,
                    host
                ),
                Level::Ok,
            ));
        }
        self.attach_sync(host, cx);
    }

    /// Les lignes de la section « Hôtes Agents distants ».
    pub(super) fn attachment_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let color = move |level: Level| match level {
            Level::Muted => t.fg_muted,
            Level::Ok => t.fg_soft,
            Level::Warn => t.diag_warning,
            Level::Error => t.diag_error,
        };
        let small = |cx: &Context<Self>, id: ElementId, s: String, level: Level| {
            div()
                .id(id)
                .role(Role::Status)
                .aria_label(s.clone())
                .mt(px(4.0))
                .text_role(typography::DESCRIPTION, cx)
                .text_color(color(level))
                .child(s)
        };
        let name = |prefix: &str, key: &str| ElementId::Name(format!("attach-{prefix}-{key}").into());
        let state = &mut self.attachment;
        let (intro, level) = intro(state.trial.is_some());
        let mut rows = vec![row()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(div().text_color(t.fg).child(tr("Continue elsewhere", "Continuer ailleurs")))
                    .child(small(cx,"attach-intro".into(), intro, level))
                    .when(state.trial.is_none(), |d| {
                        d.child(small(cx,
                            "attach-devices-none".into(),
                            if inser_core::harness::attachment::link::host::DOOR {
                                tr(
                                    "In development, an iPhone simulated on this Mac can open them: see “Another copy of Inser” above. No real phone, tablet or web browser can yet.",
                                    "En développement, un iPhone simulé sur ce Mac peut les ouvrir : voir « Autre copie d’Inser » ci-dessus. Aucun vrai téléphone, tablette ou navigateur ne le peut encore.",
                                )
                            } else {
                                tr(
                                    "Sessions on this computer cannot yet be opened on a phone, tablet or web browser.",
                                    "Les sessions de ce poste ne sont pas encore accessibles depuis un téléphone, une tablette ou un navigateur.",
                                )
                            }
                            .into(),
                            Level::Muted,
                        ))
                    })
                    .when_some(state.note.clone(), |d, (n, level)| d.child(small(cx,"attach-note".into(), n, level))),
            )
            .into_any_element()];
        let Some((bench, work)) = &state.trial else { return rows };
        for remote in work.desk().remotes() {
            let host = remote.host_id().to_owned();
            let (line, level) = host_line(remote);
            let offline = state.offline.contains(&host);
            let sync = {
                let host = host.clone();
                Button::new(name("sync", &host))
                    .name(tr_format!("Read {} again", "Relire {}", host))
                    .label(tr("Read again", "Relire"))
                    .on_click(cx.listener(move |this, _, _, cx| this.attach_sync(&host, cx)))
            };
            let toggle = {
                let host = host.clone();
                Button::new(name("link", &host))
                    .tone(Tone::Ghost)
                    .name(if offline {
                        tr_format!("Reconnect {} (recipe)", "Reconnecter {} (recette)", host)
                    } else {
                        tr_format!("Disconnect {} (recipe)", "Déconnecter {} (recette)", host)
                    })
                    .label(if offline {
                        tr("Reconnect", "Reconnecter")
                    } else {
                        tr("Disconnect", "Déconnecter")
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.attach_toggle(&host, cx)))
            };
            let resolve = {
                let host = host.clone();
                Button::new(name("resolve", &host))
                    .tone(Tone::Ghost)
                    .name(tr_format!(
                        "Answer the request on {} (recipe)",
                        "Répondre à la demande sur {} (recette)",
                        host
                    ))
                    .label(tr("Answer on host", "Répondre sur l'hôte"))
                    .on_click(cx.listener(move |this, _, _, cx| this.attach_resolve(&host, cx)))
            };
            rows.push(
                row()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(div().text_color(t.fg).child(host_name(remote)))
                            .child(small(cx, name("state", &host), line, level))
                            .when_some(scope_line(remote), |d, s| {
                                d.child(small(cx, name("scope", &host), s, Level::Muted))
                            })
                            .when_some(uncertain_line(remote), |d, s| {
                                d.child(small(cx, name("uncertain", &host), s, Level::Warn))
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(sync)
                            .child(toggle)
                            .child(resolve),
                    )
                    .into_any_element(),
            );
            if let Some(session) = remote.sessions().iter().find(|s| s.session_id == "ses-1") {
                let active = remote.timeline("ses-1").map_or(0, |tl| tl.active().len());
                let message = remote
                    .timeline("ses-1")
                    .and_then(|tl| tl.events().iter().rev().find_map(|e| e.text.as_deref()))
                    .unwrap_or("…");
                let title = tr_format!(
                    "{} · {} · turn {} · waiting for a decision: {}",
                    "{} · {} · tour {} · demandes en attente : {}",
                    host,
                    session.title,
                    session.turn,
                    active
                );
                let mut thread = div()
                    .min_w_0()
                    .flex_1()
                    .pl(px(16.0))
                    .child(small(cx, name("thread", &host), title, Level::Ok))
                    .child(small(cx, name("message", &host), message.to_owned(), Level::Ok));
                if let Some(blocked) = inser_core::harness::attachment::web::send_blocker(remote) {
                    thread = thread.child(small(cx, name("blocked", &host), blocked.explain(), Level::Warn));
                }
                rows.push(row().child(thread).into_any_element());
            }
            if !remote.state().closed() || work.draft(&host, "ses-1").is_some() {
                let initial = work.draft(&host, "ses-1").map(|d| d.text.as_str());
                let field_state = state.fields.get(
                    &host,
                    initial,
                    false,
                    |s| s.placeholder(tr_format!("Message to {}", "Message pour {}", host)),
                    Self::attach_edited,
                    window,
                    cx,
                );
                let send = Button::new(name("send", &host))
                    .name(tr_format!("Send to {}", "Envoyer à {}", host))
                    .label(tr_format!("Send to {}", "Envoyer à {}", host))
                    .disabled(
                        !state.fields.filled(&host, true, cx)
                            || !remote.can(inser_core::harness::attachment::Operation::TurnSend),
                    )
                    .on_click(cx.listener({
                        let h = host.clone();
                        move |this, _, w, cx| this.attach_send(&h, w, cx)
                    }));
                rows.push(
                    row()
                        .child(field(&field_state, window, cx).flex_1())
                        .child(send)
                        .into_any_element(),
                );
            }
            for device in bench.devices(&host) {
                let (line, level) = device_line(&device);
                let key = format!("{host}-{}", device.device);
                let revoke = (device.state == DeviceState::Active).then(|| {
                    let (host, id) = (host.clone(), device.device.clone());
                    Button::new(name("revoke", &key))
                        .tone(Tone::Warn)
                        .name(tr_format!("Revoke {} on {}", "Retirer {} de {}", id, host))
                        .label(tr("Revoke", "Retirer"))
                        .on_click(cx.listener(move |this, _, _, cx| this.attach_revoke(&host, &id, cx)))
                });
                rows.push(
                    row()
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .pl(px(16.0))
                                .child(div().text_color(t.fg).child(tr_format!(
                                    "{} on {}",
                                    "{} sur {}",
                                    device.device,
                                    host
                                )))
                                .child(small(cx, name("device", &key), line, level)),
                        )
                        .children(revoke)
                        .into_any_element(),
                );
            }
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::harness::attachment::client::Desk;
    use inser_core::harness::attachment::{
        Authority, Call, ClientKind, Code, Consent, Failure, Operation, Refusal, Reply, Transport,
    };
    use inser_core::harness::mobile::{Event, HostSource, JournalSource, ProjectSource, SessionSource};
    use inser_core::i18n::{Language, with_language};

    const NOW: i64 = 1_800_000_000_000;

    struct Hosts(Vec<Authority>);

    impl Transport for Hosts {
        fn call(&mut self, call: &Call) -> Result<Result<Reply, Refusal>, Failure> {
            let host = self
                .0
                .iter_mut()
                .find(|h| h.id() == call.target.host_id)
                .ok_or(Failure::Unreachable)?;
            Ok(host.answer(call))
        }
    }

    fn host(id: &str) -> Authority {
        let source = HostSource {
            id: id.into(),
            label: "Atelier".into(),
            offered: Vec::new(),
            projects: vec![ProjectSource {
                id: "proj-1".into(),
                label: "demo".into(),
            }],
            sessions: vec![SessionSource {
                id: "ses-1".into(),
                project: "proj-1".into(),
                title: "Fil".into(),
                state: "idle".into(),
                turn: 1,
                journal: JournalSource {
                    epoch: "ep".into(),
                    retained_from: 1,
                    events: vec![Event {
                        seq: 1,
                        kind: "turn.started".into(),
                        turn: Some(1),
                        request_id: None,
                        revision: None,
                        text: None,
                    }],
                },
            }],
            requests: Vec::new(),
        };
        let mut a = Authority::new(source, "profil", 1, Operation::ALL, NOW);
        let ops = [Operation::SessionsRead, Operation::ThreadRead];
        a.consent(Consent {
            device: "desk".into(),
            account: "acct".into(),
            client: ClientKind::Desktop,
            host_id: id.into(),
            profile: "profil".into(),
            owner_generation: 1,
            projects: ["proj-1".to_string()].into(),
            operations: ops.into_iter().collect(),
            duration_ms: 3_600_000,
        })
        .unwrap();
        a
    }

    fn synced() -> (Desk, Hosts) {
        let mut hosts = Hosts(vec![host("host-a"), host("host-b")]);
        let mut desk = Desk::new("desk", "acct", ClientKind::Desktop);
        for h in ["host-a", "host-b"] {
            desk.attach(h, "Atelier");
            desk.sync(&mut hosts, h, &["ses-1"], NOW).unwrap();
        }
        (desk, hosts)
    }

    #[test]
    fn without_a_transport_the_section_explains_and_offers_nothing() {
        let (line, level) = intro(false);
        assert_eq!(level, Level::Muted);
        assert!(line.contains("inser.attach/1") && line.contains("SSH"), "{line}");
        with_language(Language::French, || {
            assert!(intro(false).0.contains("aucun droit Agents"))
        });
        assert!(intro(true).0.contains("no network"));
        // Sans banc demandé et compilé : aucun hôte simulé.
        assert!(AttachmentState::default().trial.is_none());
    }

    #[test]
    fn homonymous_hosts_are_always_told_apart_with_state_last_sync_and_scope() {
        let (desk, _) = synced();
        let a = desk.remote("host-a").unwrap();
        let b = desk.remote("host-b").unwrap();
        assert_eq!(a.label(), b.label());
        assert_eq!(
            (host_name(a), host_name(b)),
            ("Atelier · host-a".into(), "Atelier · host-b".into())
        );
        let (line, level) = host_line(b);
        assert_eq!(level, Level::Ok);
        assert!(
            line == format!("Online · last sync: {}", moment(Some(NOW), now_ms())) && !line.contains("UTC"),
            "{line}"
        );
        assert_eq!(
            scope_line(b).unwrap(),
            "Projects: proj-1 · Allowed: List sessions, Read threads"
        );
        with_language(Language::French, || {
            assert!(host_line(b).0.starts_with("En ligne · dernière synchronisation : "));
            assert_eq!(
                scope_line(b).unwrap(),
                "Projets : proj-1 · Autorisé : Lister les sessions, Lire les fils"
            );
        });
    }

    #[test]
    fn a_revoked_host_shows_why_and_keeps_no_scope_while_devices_show_their_state() {
        let (mut desk, mut hosts) = synced();
        hosts.0[1].revoke("desk");
        assert_eq!(desk.sync(&mut hosts, "host-b", &["ses-1"], NOW + 1), Err(Code::Revoked));
        let b = desk.remote("host-b").unwrap();
        let (line, level) = host_line(b);
        assert_eq!(level, Level::Error);
        assert!(
            line.starts_with("Access revoked · last sync: ") && line.contains("Local copies of its data were cleared"),
            "{line}"
        );
        assert!(scope_line(b).is_none());
        let devices = hosts.0[1].devices();
        let (line, level) = device_line(&devices[0]);
        assert_eq!(level, Level::Error);
        assert!(
            line.starts_with("Computer · Revoked · acct · until ") && line.contains("projects: proj-1"),
            "{line}"
        );
        with_language(Language::French, || {
            assert!(
                device_line(&devices[0])
                    .0
                    .starts_with("Poste · Retiré · acct · jusqu'au ")
            )
        });
        // A n'est pas touché.
        assert_eq!(host_line(desk.remote("host-a").unwrap()).1, Level::Ok);
        assert_eq!(device_line(&hosts.0[0].devices()[0]).1, Level::Ok);
    }

    #[test]
    fn an_offline_host_keeps_its_last_sync_visible() {
        let (mut desk, _) = synced();
        let mut gone = Hosts(Vec::new());
        assert_eq!(
            desk.sync(&mut gone, "host-b", &["ses-1"], NOW + 60_000),
            Err(Code::HostOffline)
        );
        let (line, level) = host_line(desk.remote("host-b").unwrap());
        assert_eq!(level, Level::Warn);
        assert!(
            line.starts_with("Offline · last sync: ") && line.contains(&moment(Some(NOW), now_ms())),
            "{line}"
        );
    }
}
