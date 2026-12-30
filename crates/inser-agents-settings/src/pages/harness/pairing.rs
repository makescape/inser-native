//! MOB-02 · T239 · « Téléphones et tablettes » : les appareils associés à ce poste, leur portée,
//! leur dernière synchronisation, le reçu du dernier changement de droits, les invitations à
//! usage unique et le retrait.
//!
//! Cette version ne sert aucun transport d'association : en production, la section dit pourquoi
//! et ne propose aucune action. Le banc de recette hors ligne (`--features automation`,
//! `INSER_HARNESS=mock`, `INSER_PAIR_RECIPE=mob02`) remplit la même vue avec un hôte synthétique
//! à deux projets, une tablette associée et un téléphone à inviter, sans réseau ni secret réel.
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use inser_agents_ui::widgets::settings_ui::{Button, Tone, row};
use inser_core::harness::attachment::pairing::{
    ChangeKind, DeviceSide, InvitationState, InvitationView, PHONE_RECIPE, PairBench, PairCode, RightsChange,
    pairing_availability,
};
use inser_core::harness::attachment::web::when;
use inser_core::harness::attachment::{Code, DeviceState, DeviceView};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::typography::{self, Typography as _};

use super::HarnessPage;
use super::attachment::{device_line, state_level};
use super::service::Level;

const MIN: i64 = 60_000;

/// L'introduction de la section : ce que fait l'association, et si elle est servie.
pub fn intro(recipe: bool) -> (String, Level) {
    if recipe {
        return (
            tr(
                "Offline recipe: one synthetic host with two projects, two synthetic devices, a simulated host clock. No network, no real code.",
                "Recette hors ligne : un hôte synthétique à deux projets, deux appareils synthétiques, une horloge d'hôte simulée. Aucun réseau, aucun vrai code.",
            )
            .into(),
            Level::Warn,
        );
    }
    match pairing_availability() {
        Ok(()) => (tr("No device paired.", "Aucun appareil associé.").into(), Level::Muted),
        // La porte d'un iPhone simulé se règle avec l'accès des autres copies : une seule liste d'appareils.
        Err(_) if inser_core::harness::attachment::link::host::DOOR => (
            tr(
                "In development, an iPhone simulated on this Mac pairs under “Another copy of Inser”. No real phone or tablet can join this computer yet.",
                "En développement, un iPhone simulé sur ce Mac s’associe dans « Autre copie d’Inser ». Aucun vrai téléphone ni tablette ne peut encore rejoindre ce poste.",
            )
            .into(),
            Level::Muted,
        ),
        Err(reason) => (reason, Level::Muted),
    }
}

/// La dernière synchronisation vue par l'hôte, jamais devinée.
pub fn sync_line(last_seen: Option<i64>) -> String {
    match last_seen {
        Some(ms) => tr_format!("Last sync: {}", "Dernière synchronisation : {}", when(Some(ms))),
        None => tr("Never synced with this host", "Jamais synchronisé avec cet hôte").into(),
    }
}

/// Un appareil associé : type, état, compte, échéance, portée, puis sa dernière synchronisation.
pub fn device_summary(device: &DeviceView, last_seen: Option<i64>) -> (String, Level) {
    let (line, level) = device_line(device);
    (format!("{line} · {}", sync_line(last_seen)), level)
}

/// Le reçu du dernier changement de droits et s'il a été pris en compte par l'appareil.
pub fn rights_line(change: &RightsChange) -> (String, Level) {
    let operations: Vec<&str> = change.operations.iter().map(|o| o.label()).collect();
    let what = match change.kind {
        ChangeKind::Revoked => tr_format!(
            "{} · version {} · at {}",
            "{} · version {} · le {}",
            change.kind.label(),
            change.grant_version,
            when(Some(change.at_ms))
        ),
        _ => tr_format!(
            "{} · version {} · projects: {} · {} · until {} · at {}",
            "{} · version {} · projets : {} · {} · jusqu'au {} · le {}",
            change.kind.label(),
            change.grant_version,
            change.projects.join(", "),
            operations.join(", "),
            when(Some(change.expires_at_ms)),
            when(Some(change.at_ms))
        ),
    };
    match change.applied_at_ms {
        Some(at) => (
            tr_format!(
                "Receipt: {}. Taken into account by the device at {}.",
                "Reçu : {}. Pris en compte par l'appareil le {}.",
                what,
                when(Some(at))
            ),
            Level::Ok,
        ),
        None => (
            tr_format!(
                "Receipt: {}. Waiting for the device to reconnect.",
                "Reçu : {}. En attente de la reconnexion de l'appareil.",
                what
            ),
            Level::Warn,
        ),
    }
}

/// Une invitation, sans son code : état, destinataire, portée et validité.
pub fn invitation_line(view: &InvitationView) -> (String, Level) {
    let operations: Vec<&str> = view.scope.operations.iter().map(|o| o.label()).collect();
    let projects: Vec<&str> = view.scope.projects.iter().map(String::as_str).collect();
    let level = match view.state {
        InvitationState::Pending => Level::Warn,
        InvitationState::Consumed => Level::Ok,
        InvitationState::Cancelled
        | InvitationState::Expired
        | InvitationState::Locked
        | InvitationState::Stale => Level::Muted,
    };
    let mut line = tr_format!(
        "{} · {} · {} · {} · projects: {} · {} · valid until {}",
        "{} · {} · {} · {} · projets : {} · {} · valable jusqu'au {}",
        view.id,
        view.state.label(),
        view.destination.client.label(),
        view.destination.account,
        projects.join(", "),
        operations.join(", "),
        when(Some(view.expires_at_ms))
    );
    if let Some(device) = &view.device {
        line = tr_format!("{} · used by {}", "{} · utilisée par {}", line, device);
    }
    (line, level)
}

/// Ce que voit un appareil synthétique de la recette, d'après sa dernière lecture.
pub fn seen_line(device: &str, side: &DeviceSide) -> (String, Level) {
    let Some(state) = side.state else {
        return (
            tr_format!("{}: not attached", "{} : non rattaché", device),
            Level::Muted,
        );
    };
    let threads: Vec<String> = side
        .threads
        .iter()
        .map(|t| {
            tr_format!(
                "{} ({}) turn {}: {}",
                "{} ({}) tour {} : {}",
                t.session,
                t.project,
                t.turn,
                t.last.as_deref().unwrap_or("…")
            )
        })
        .collect();
    let seen = if threads.is_empty() {
        tr("nothing visible", "rien de visible").to_owned()
    } else {
        threads.join(" · ")
    };
    (
        tr_format!(
            "{} sees · {} · last sync: {} · {}",
            "{} voit · {} · dernière synchronisation : {} · {}",
            device,
            state.label(),
            when(side.last_sync_ms),
            seen
        ),
        state_level(state),
    )
}

/// La note d'un refus d'association : le code et son explication, sans secret.
pub fn refusal_note(code: PairCode) -> (String, Level) {
    (code.explain().to_owned(), Level::Warn)
}

/// Le résultat d'un envoi brut au nom d'un appareil : seul l'hôte tranche.
pub fn probe_note(device: &str, outcome: Option<Code>) -> (String, Level) {
    match outcome {
        Some(code) => (
            tr_format!(
                "Write attempt from {} refused by the host: {}",
                "Écriture tentée depuis {} refusée par l'hôte : {}",
                device,
                code.explain()
            ),
            Level::Ok,
        ),
        None => (
            tr_format!(
                "Write attempt from {} was admitted by the host.",
                "Écriture tentée depuis {} admise par l'hôte.",
                device
            ),
            Level::Error,
        ),
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Ce que la section garde : le banc de recette s'il est demandé, la dernière note.
pub struct PairingState {
    bench: Option<PairBench>,
    pub note: Option<(String, Level)>,
    note_device: Option<String>,
}

impl Default for PairingState {
    fn default() -> Self {
        Self {
            bench: PairBench::open(now_ms()),
            note: None,
            note_device: None,
        }
    }
}

impl HarnessPage {
    fn pair_with(&mut self, cx: &mut Context<Self>, act: impl FnOnce(&mut PairBench) -> Option<(String, Level)>) {
        let Some(bench) = self.pairing.bench.as_mut() else {
            return;
        };
        self.pairing.note_device = None;
        self.pairing.note = act(bench);
        cx.notify();
    }

    fn pair_invite(&mut self, cx: &mut Context<Self>) {
        self.pair_with(cx, |bench| {
            Some(match bench.invite_phone() {
                Ok(view) => (
                    tr_format!(
                        "Invitation {} issued for {}, read-only on beta. Its code is handed to the device once and never shown here.",
                        "Invitation {} émise pour {}, en lecture seule sur beta. Son code est remis une fois à l'appareil et n'est jamais affiché ici.",
                        view.id,
                        PHONE_RECIPE
                    ),
                    Level::Ok,
                ),
                Err(code) => refusal_note(code),
            })
        });
    }

    fn pair_claim(&mut self, cx: &mut Context<Self>) {
        self.pair_with(cx, |bench| {
            Some(match bench.claim_phone() {
                Ok(paired) => (
                    tr_format!(
                        "{} paired with {} · version {} · projects: {}",
                        "{} associé à {} · version {} · projets : {}",
                        paired.device,
                        paired.host_id,
                        paired.grant_version,
                        paired.projects.join(", ")
                    ),
                    Level::Ok,
                ),
                Err(code) => refusal_note(code),
            })
        });
    }

    fn pair_reuse(&mut self, cx: &mut Context<Self>) {
        self.pair_with(cx, |bench| {
            let before = bench.devices().len();
            Some(match bench.reuse_invitation() {
                Ok(_) => (
                    tr("The invitation was accepted twice.", "L'invitation a été acceptée deux fois.").into(),
                    Level::Error,
                ),
                Err(code) => {
                    let (text, _) = refusal_note(code);
                    let count = bench.devices().len();
                    (
                        tr_format!(
                            "Reuse refused: {} Devices: {} before, {} after.",
                            "Réutilisation refusée : {} Appareils : {} avant, {} après.",
                            text,
                            before,
                            count
                        ),
                        if count == before { Level::Ok } else { Level::Error },
                    )
                }
            })
        });
    }

    fn pair_cancel(&mut self, cx: &mut Context<Self>) {
        self.pair_with(cx, |bench| {
            Some(if bench.cancel_invitation() {
                (tr("Invitation cancelled.", "Invitation annulée.").into(), Level::Ok)
            } else {
                (
                    tr(
                        "No unused invitation to cancel. A used one is withdrawn by revoking the device.",
                        "Aucune invitation inutilisée à annuler. Une invitation utilisée se retire en retirant l'appareil.",
                    )
                    .into(),
                    Level::Muted,
                )
            })
        });
    }

    fn pair_clock(&mut self, cx: &mut Context<Self>) {
        self.pair_with(cx, |bench| {
            bench.advance_clock(16 * MIN);
            Some((
                tr_format!(
                    "Simulated host clock: {}. The system clock is not touched.",
                    "Horloge simulée de l'hôte : {}. L'horloge du système n'est pas modifiée.",
                    when(Some(bench.now_ms()))
                ),
                Level::Muted,
            ))
        });
    }

    fn pair_sync(&mut self, cx: &mut Context<Self>) {
        self.pair_with(cx, |bench| {
            bench.sync_devices();
            None
        });
    }

    fn pair_probe(&mut self, device: &str, cx: &mut Context<Self>) {
        self.pair_with(cx, |bench| Some(probe_note(device, bench.probe_write(device))));
        self.pairing.note_device = Some(device.into());
    }

    fn pair_restrict(&mut self, device: &str, cx: &mut Context<Self>) {
        self.pair_with(cx, |bench| {
            Some(match bench.restrict_read_only(device) {
                Ok(()) => (
                    tr_format!(
                        "{} reduced to read-only on beta. Its receipt waits for the device to reconnect.",
                        "{} réduit à la lecture seule sur beta. Son reçu attend la reconnexion de l'appareil.",
                        device
                    ),
                    Level::Ok,
                ),
                Err(code) => (code.explain().to_owned(), Level::Warn),
            })
        });
        self.pairing.note_device = Some(device.into());
    }

    fn pair_revoke(&mut self, device: &str, cx: &mut Context<Self>) {
        self.pair_with(cx, |bench| {
            bench.revoke(device).then(|| {
                (
                    tr_format!(
                        "{} can no longer reach {}. Host sessions keep running.",
                        "{} ne peut plus joindre {}. Les sessions de l'hôte continuent.",
                        device,
                        bench.host_id()
                    ),
                    Level::Ok,
                )
            })
        });
        self.pairing.note_device = Some(device.into());
    }

    /// Les lignes de la section « Téléphones et tablettes ».
    pub(super) fn pairing_rows(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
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
        let name = |prefix: &str, key: &str| ElementId::Name(format!("pair-{prefix}-{key}").into());
        let state = &self.pairing;
        let (intro, level) = intro(state.bench.is_some());
        let mut rows = vec![row()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(div().text_color(t.fg).child(tr("Phones and tablets", "Téléphones et tablettes")))
                    .child(small(cx, "pair-intro".into(), intro, level))
                    .child(small(
                        cx,
                        "pair-rule".into(),
                        tr(
                            "Each device only gets the host, projects, actions and duration you choose here. Pairing never extends them; widening needs a new invitation.",
                            "Chaque appareil n'obtient que l'hôte, les projets, les actions et la durée choisis ici. L'association ne les étend jamais ; élargir exige une nouvelle invitation.",
                        )
                        .into(),
                        Level::Muted,
                    ))
                    .when_some(state.note.clone().filter(|_| state.note_device.is_none()), |d, (n, level)| d.child(small(cx, "pair-note".into(), n, level))),
            )
            .into_any_element()];
        let Some(bench) = &state.bench else { return rows };
        let host = bench.host_id().to_owned();
        let button = |id: &str, label: &'static str, help: String, tone: Tone| {
            Button::new(name("action", id)).tone(tone).name(help).label(label)
        };
        rows.push(
            row()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(div().text_color(t.fg).child(format!("{} · {}", bench.host_label(), host)))
                        .child(small(
                            cx,
                            "pair-clock".into(),
                            tr_format!(
                                "Simulated host clock: {}",
                                "Horloge simulée de l'hôte : {}",
                                when(Some(bench.now_ms()))
                            ),
                            Level::Muted,
                        )),
                )
                .into_any_element(),
        );
        rows.push(
            row()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            button(
                                "invite",
                                tr("Invite phone (read-only, beta)", "Inviter le téléphone (lecture seule, beta)"),
                                tr_format!(
                                    "Invite {} read-only on beta (recipe)",
                                    "Inviter {} en lecture seule sur beta (recette)",
                                    PHONE_RECIPE
                                ),
                                Tone::Default,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.pair_invite(cx))),
                        )
                        .child(
                            button(
                                "claim",
                                tr("Phone uses invitation", "Le téléphone utilise l'invitation"),
                                tr_format!(
                                    "{} presents the invitation (recipe)",
                                    "{} présente l'invitation (recette)",
                                    PHONE_RECIPE
                                ),
                                Tone::Ghost,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.pair_claim(cx))),
                        )
                        .child(
                            button(
                                "reuse",
                                tr("Reuse invitation", "Réutiliser l'invitation"),
                                tr(
                                    "Another device presents the same invitation (recipe)",
                                    "Un autre appareil présente la même invitation (recette)",
                                )
                                .into(),
                                Tone::Ghost,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.pair_reuse(cx))),
                        )
                        .child(
                            button(
                                "cancel",
                                tr("Cancel invitation", "Annuler l'invitation"),
                                tr("Cancel the last unused invitation", "Annuler la dernière invitation inutilisée").into(),
                                Tone::Ghost,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.pair_cancel(cx))),
                        )
                        .child(
                            button(
                                "clock",
                                tr("Host clock +16 min", "Horloge de l'hôte +16 min"),
                                tr(
                                    "Advance the simulated host clock by 16 minutes (recipe)",
                                    "Avancer l'horloge simulée de l'hôte de 16 minutes (recette)",
                                )
                                .into(),
                                Tone::Ghost,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.pair_clock(cx))),
                        )
                        .child(
                            button(
                                "sync",
                                tr("Sync devices", "Synchroniser les appareils"),
                                tr(
                                    "Host work continues, then each device reads the host (recipe)",
                                    "Le travail de l'hôte avance, puis chaque appareil relit l'hôte (recette)",
                                )
                                .into(),
                                Tone::Ghost,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.pair_sync(cx))),
                        ),
                )
                .into_any_element(),
        );
        for (n, invitation) in bench.invitations().iter().enumerate() {
            let (line, level) = invitation_line(invitation);
            rows.push(
                row()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .pl(px(16.0))
                            .child(small(cx, name("invitation", &n.to_string()), line, level)),
                    )
                    .into_any_element(),
            );
        }
        for device in bench.devices() {
            let id = device.device.clone();
            let (line, level) = device_summary(&device, bench.last_seen(&id));
            let active = device.state == DeviceState::Active;
            let actions = div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child({
                    let d = id.clone();
                    Button::new(name("probe", &id))
                        .tone(Tone::Ghost)
                        .name(tr_format!(
                            "Try a write as {} (recipe)",
                            "Tenter une écriture au nom de {} (recette)",
                            id
                        ))
                        .label(tr("Try a write", "Tenter une écriture"))
                        .on_click(cx.listener(move |this, _, _, cx| this.pair_probe(&d, cx)))
                })
                .when(active, |d| {
                    let (r, v) = (id.clone(), id.clone());
                    d.child(
                        Button::new(name("restrict", &id))
                            .tone(Tone::Ghost)
                            .name(tr_format!(
                                "Reduce {} to read-only on beta",
                                "Réduire {} à la lecture seule sur beta",
                                id
                            ))
                            .label(tr("Read-only on beta", "Lecture seule sur beta"))
                            .on_click(cx.listener(move |this, _, _, cx| this.pair_restrict(&r, cx))),
                    )
                    .child(
                        Button::new(name("revoke", &id))
                            .tone(Tone::Warn)
                            .name(tr_format!("Revoke {} on {}", "Retirer {} de {}", id, host))
                            .label(tr("Revoke", "Retirer"))
                            .on_click(cx.listener(move |this, _, _, cx| this.pair_revoke(&v, cx))),
                    )
                });
            let rights = bench.rights_receipt(&id).map(|c| rights_line(&c));
            let (seen, seen_level) = seen_line(&id, &bench.seen_by(&id));
            rows.push(
                row()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .pl(px(16.0))
                            .child(div().text_color(t.fg).child(tr_format!("{} on {}", "{} sur {}", id, host)))
                            .child(small(cx, name("device", &id), line, level))
                            .when_some(rights, |d, (r, l)| d.child(small(cx, name("rights", &id), r, l)))
                            .child(small(cx, name("seen", &id), seen, seen_level))
                            .when_some(
                                state.note.clone().filter(|_| state.note_device.as_ref() == Some(&id)),
                                |d, (note, level)| d.child(small(cx, name("result", &id), note, level)),
                            ),
                    )
                    .child(actions)
                    .into_any_element(),
            );
        }
        if bench.devices().iter().all(|d| d.device != PHONE_RECIPE) {
            let (seen, level) = seen_line(PHONE_RECIPE, &bench.seen_by(PHONE_RECIPE));
            rows.push(
                row()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .pl(px(16.0))
                            .child(small(cx, name("seen", PHONE_RECIPE), seen, level)),
                    )
                    .into_any_element(),
            );
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::harness::attachment::client::LinkState;
    use inser_core::harness::attachment::pairing::{Offer, Scope, Secret, ThreadSeen};
    use inser_core::harness::attachment::{Authority, ClientKind, Operation};
    use inser_core::harness::mobile::{HostSource, ProjectSource};
    use inser_core::i18n::{Language, with_language};

    const NOW: i64 = 1_800_000_000_000;

    fn host() -> Authority {
        let source = HostSource {
            id: "host-1".into(),
            label: "Atelier".into(),
            offered: Vec::new(),
            projects: vec![
                ProjectSource {
                    id: "proj-a".into(),
                    label: "alpha".into(),
                },
                ProjectSource {
                    id: "proj-b".into(),
                    label: "beta".into(),
                },
            ],
            sessions: Vec::new(),
            requests: Vec::new(),
        };
        Authority::new(source, "profil", 1, Operation::ALL, NOW)
    }

    fn offer() -> Offer {
        Offer {
            account: "acct".into(),
            client: ClientKind::Mobile,
            scope: Scope {
                projects: ["proj-b".to_string()].into(),
                operations: [Operation::SessionsRead, Operation::ThreadRead].into(),
                duration_ms: 3_600_000,
            },
            ttl_ms: 10 * MIN,
        }
    }

    const SECRET: &str = "synthetic-secret-view-0123456789abcdef";

    #[test]
    fn without_a_transport_the_pairing_section_explains_and_offers_nothing() {
        let (line, level) = intro(false);
        assert_eq!(level, Level::Muted);
        // Une construction publiée n'a aucun transport ; en développement, seul un iPhone simulé en a un.
        let (en, fr) = if cfg!(debug_assertions) {
            ("No real phone or tablet can join", "Aucun vrai téléphone ni tablette")
        } else {
            ("no phone or tablet can join", "aucune invitation ne peut être remise")
        };
        assert!(line.contains(en), "{line}");
        with_language(Language::French, || assert!(intro(false).0.contains(fr)));
        assert!(intro(true).0.contains("No network"));
        assert!(PairingState::default().bench.is_none());
    }

    #[test]
    fn an_invitation_line_shows_scope_and_state_but_never_its_code() {
        let mut host = host();
        let issued = host.invite(offer(), Secret::new(SECRET).unwrap()).unwrap();
        let (line, level) = invitation_line(&issued.view);
        assert_eq!(level, Level::Warn);
        assert!(
            line.starts_with("inv-1 · Waiting for the device · Phone or tablet · acct · projects: proj-b · List sessions, Read threads · valid until "),
            "{line}"
        );
        assert!(!line.contains(SECRET));
        with_language(Language::French, || {
            let (fr, _) = invitation_line(&issued.view);
            assert!(fr.starts_with("inv-1 · En attente de l'appareil · Téléphone ou tablette · acct · projets : proj-b"), "{fr}");
        });
        host.cancel_invitation("inv-1");
        let (line, level) = invitation_line(&host.invitations()[0]);
        assert_eq!(level, Level::Muted);
        assert!(line.contains("Cancelled"), "{line}");
    }

    #[test]
    fn a_device_shows_scope_last_sync_and_its_rights_receipt_in_both_languages() {
        let mut host = host();
        host.consent(inser_core::harness::attachment::Consent {
            device: "dev-phone".into(),
            account: "acct".into(),
            client: ClientKind::Mobile,
            host_id: "host-1".into(),
            profile: "profil".into(),
            owner_generation: 1,
            projects: ["proj-a".to_string(), "proj-b".into()].into(),
            operations: [Operation::SessionsRead, Operation::ThreadRead].into(),
            duration_ms: 3_600_000,
        })
        .unwrap();
        let device = host.devices()[0].clone();
        let (line, level) = device_summary(&device, None);
        assert_eq!(level, Level::Ok);
        assert!(line.starts_with("Phone or tablet · Active · acct · until "), "{line}");
        assert!(line.ends_with("Never synced with this host"), "{line}");
        assert!(device_summary(&device, Some(NOW)).0.ends_with(&format!("Last sync: {}", when(Some(NOW)))));

        let (rights, level) = rights_line(host.rights_receipt("dev-phone").unwrap());
        assert_eq!(level, Level::Warn);
        assert!(rights.starts_with("Receipt: Access granted · version 1 · projects: proj-a, proj-b"), "{rights}");
        assert!(rights.ends_with("Waiting for the device to reconnect."), "{rights}");

        host.now_ms = NOW + MIN;
        host.restrict("dev-phone", ["proj-b".to_string()].into(), [Operation::SessionsRead].into())
            .unwrap();
        let change = host.rights_receipt("dev-phone").unwrap().clone();
        with_language(Language::French, || {
            let (fr, _) = rights_line(&change);
            assert!(fr.starts_with("Reçu : Accès réduit · version 2 · projets : proj-b · Lister les sessions"), "{fr}");
            assert!(fr.ends_with("En attente de la reconnexion de l'appareil."), "{fr}");
            assert!(device_summary(&device, None).0.ends_with("Jamais synchronisé avec cet hôte"));
        });
        let applied = RightsChange {
            applied_at_ms: Some(NOW + 2 * MIN),
            ..change
        };
        let (line, level) = rights_line(&applied);
        assert_eq!(level, Level::Ok);
        assert!(line.contains("Taken into account by the device at "), "{line}");
        host.revoke("dev-phone");
        let (line, _) = rights_line(host.rights_receipt("dev-phone").unwrap());
        assert!(line.starts_with("Receipt: Access revoked · version 2 · at "), "{line}");
    }

    #[test]
    fn what_each_device_sees_and_host_refusals_are_explained() {
        let side = DeviceSide {
            state: Some(LinkState::Online),
            last_sync_ms: Some(NOW),
            sessions: vec!["ses-b".into()],
            threads: vec![ThreadSeen {
                session: "ses-b".into(),
                project: "beta".into(),
                turn: 1,
                last: Some("witness B: cherry".into()),
            }],
        };
        let (line, level) = seen_line("recipe-phone", &side);
        assert_eq!(level, Level::Ok);
        assert!(line.starts_with("recipe-phone sees · Online · last sync: "), "{line}");
        assert!(line.ends_with("ses-b (beta) turn 1: witness B: cherry"), "{line}");
        let revoked = DeviceSide {
            state: Some(LinkState::Revoked),
            ..DeviceSide::default()
        };
        let (line, level) = seen_line("recipe-phone", &revoked);
        assert_eq!(level, Level::Error);
        assert!(line.contains("Access revoked") && line.ends_with("nothing visible"), "{line}");
        with_language(Language::French, || {
            assert!(seen_line("recipe-phone", &revoked).0.ends_with("rien de visible"));
            assert!(seen_line("x", &DeviceSide::default()).0.ends_with("non rattaché"));
        });
        let (line, level) = probe_note("recipe-phone", Some(Code::OperationMissing));
        assert_eq!(level, Level::Ok);
        assert!(line.contains("refused by the host") && line.contains("not allowed"), "{line}");
        assert_eq!(probe_note("recipe-phone", None).1, Level::Error);
        let (line, _) = refusal_note(PairCode::InvitationUsed);
        assert!(line.contains("No device was added"), "{line}");
    }
}
