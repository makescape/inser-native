//! US39 · T203 · « Continuer après avoir quitté » : le choix lié ou persistant du profil Kernel,
//! l'état de l'hôte, les travaux et décisions en cours, les effets incertains, le démarrage du
//! service et son arrêt contrôlé, indépendant des fenêtres.
//!
//! Le mode persistant n'est offert que si l'application sert la commande dédiée
//! (`HarnessState::declare_service_entry`). Sinon la section l'explique et le profil reste lié :
//! la fermeture ordinaire ne change pas. Le rattachement des fenêtres au service relève du lien
//! de session (`store/connect.rs`), hors de cette page.
use std::sync::Arc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, div, px,
};
use inser_agents_ui::widgets::settings_ui::{Button, Tone, row};
use inser_core::harness::service::{HostStatus, Mode, Owner, StopDecision, Uncertain};
use inser_core::harness::{ModeChange, ServiceSummary};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_core::Core;
use inser_ui::TokensExt as _;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::store::{AgentsStore, HarnessLink, View};
use super::{HarnessPage, core_of};
use crate::controls::segmented_enabled;
use crate::pages::engine_setup::spin_icon;

/// Le ton d'une ligne d'état.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Muted,
    Ok,
    Warn,
    Error,
}

/// Le choix offert : la valeur montrée, s'il peut changer, et pourquoi pas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeChoice {
    pub value: Mode,
    pub enabled: bool,
    pub note: Option<String>,
}

pub fn mode_choice(summary: &ServiceSummary) -> ModeChoice {
    let (value, unreadable) = match &summary.view.mode {
        Ok(mode) => (*mode, None),
        Err(reason) => (Mode::Bound, Some(reason.clone())),
    };
    if let Some(reason) = unreadable {
        return ModeChoice { value, enabled: false, note: Some(reason) };
    }
    if !matches!(summary.view.owner, Owner::Absent) {
        let note = tr(
            "Stop the background service before going back to bound mode.",
            "Arrête le service en arrière-plan avant de revenir au mode lié.",
        );
        return ModeChoice { value, enabled: false, note: Some(note.into()) };
    }
    if value == Mode::Bound {
        if let Some(reason) = &summary.view.incompatible {
            return ModeChoice { value, enabled: false, note: Some(reason.clone()) };
        }
        if !summary.available {
            let note = tr(
                "This build of Inser cannot keep the harness running after quitting yet. Quitting stops active turns.",
                "Cette version d'Inser ne peut pas encore garder le harness actif après avoir quitté. Quitter arrête les tours en cours.",
            );
            return ModeChoice { value, enabled: false, note: Some(note.into()) };
        }
    }
    ModeChoice { value, enabled: true, note: None }
}

pub fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::Bound => tr("Stop with Inser", "S'arrêter avec Inser"),
        Mode::Persistent => tr("Keep running", "Continuer"),
    }
}

/// L'état de l'hôte en une ligne.
pub fn host_line(summary: &ServiceSummary) -> (String, Level) {
    let persistent = summary.view.mode == Ok(Mode::Persistent);
    match &summary.view.owner {
        Owner::Absent if persistent && summary.bound_running => (
            tr(
                "The harness still runs with this window. Background mode applies once it stops: quitting now stops active turns.",
                "Le harness tourne encore avec cette fenêtre. Le mode en arrière-plan s'applique après son arrêt : quitter maintenant arrête les tours en cours.",
            )
            .into(),
            Level::Warn,
        ),
        Owner::Absent if persistent && summary.view.stopped => (
            tr(
                "You stopped the background service. It stays stopped until you start it, even after Inser restarts.",
                "Tu as arrêté le service en arrière-plan. Il reste arrêté jusqu'à ce que tu le démarres, même si Inser redémarre.",
            )
            .into(),
            Level::Warn,
        ),
        Owner::Absent if persistent => (
            tr(
                "Background service stopped. Start it to run turns on this profile.",
                "Service en arrière-plan arrêté. Démarre-le pour lancer des tours sur ce profil.",
            )
            .into(),
            Level::Warn,
        ),
        Owner::Absent => (
            tr(
                "The harness runs with Inser. Quitting stops active turns. Sessions stay in the log.",
                "Le harness tourne avec Inser. Quitter arrête les tours en cours. Le journal garde les sessions.",
            )
            .into(),
            Level::Muted,
        ),
        Owner::Starting => (tr("Background service starting…", "Démarrage du service en arrière-plan…").into(), Level::Muted),
        Owner::Stopping => (tr("Background service stopping…", "Arrêt du service en arrière-plan…").into(), Level::Muted),
        Owner::Running { generation, .. } => match &summary.host {
            Some(Ok(status)) => (
                match status.clients {
                    0 | 1 => tr_format!(
                        "Background service running (start {generation}). It keeps running after you quit.",
                        "Service en arrière-plan actif (démarrage {generation}). Il continue après la fermeture."
                    ),
                    n => tr_format!(
                        "Background service running (start {generation}) · {n} windows attached. It keeps running after you quit.",
                        "Service en arrière-plan actif (démarrage {generation}) · {n} fenêtres rattachées. Il continue après la fermeture."
                    ),
                },
                Level::Ok,
            ),
            Some(Err(reason)) => (
                tr_format!("Background service running but not answering: {reason}", "Service en arrière-plan actif mais muet : {reason}"),
                Level::Warn,
            ),
            None => (tr_format!("Background service running (start {generation}).", "Service en arrière-plan actif (démarrage {generation})."), Level::Ok),
        },
        Owner::Indeterminate(reason) => (
            tr_format!(
                "Background service state unknown: {reason} Nothing starts until it is clear.",
                "État du service en arrière-plan inconnu : {reason} Rien ne démarre tant qu'il n'est pas clair."
            ),
            Level::Error,
        ),
    }
}

/// Les travaux et décisions en cours, ou l'impossibilité de les lire.
pub fn work_line(status: &HostStatus) -> String {
    let (Some(active), Some(blocking)) = (&status.active, &status.blocking) else {
        return tr(
            "Could not list active work. Stopping is refused until it can be read.",
            "Travaux actifs illisibles. L'arrêt est refusé tant qu'ils ne peuvent pas être lus.",
        )
        .into();
    };
    if active.is_empty() && blocking.is_empty() {
        return tr("No active turn and no decision waiting.", "Aucun tour actif ni décision en attente.").into();
    }
    let tours = match active.len() {
        1 => tr("1 active turn", "1 tour actif").into(),
        n => tr_format!("{n} active turns", "{n} tours actifs"),
    };
    match blocking.len() {
        0 => format!("{tours}."),
        1 => tr_format!("{tours} · 1 decision waiting for you.", "{tours} · 1 décision en attente."),
        n => tr_format!("{tours} · {n} decisions waiting for you.", "{tours} · {n} décisions en attente."),
    }
}

/// L'interruption et les effets incertains, tant qu'un écrivain ne les a pas reconnus.
pub fn uncertain_line(interrupted: Option<u64>, uncertain: &[Uncertain]) -> Option<String> {
    match (interrupted, uncertain.len()) {
        (None, 0) => None,
        (Some(generation), 0) => Some(tr_format!(
            "The background service stopped without a clean shutdown (start {generation}). Check your threads.",
            "Le service en arrière-plan s'est interrompu sans arrêt propre (démarrage {generation}). Vérifie tes fils."
        )),
        (_, n) => Some(tr_format!(
            "{n} command(s) may or may not have taken effect. They were not resent. Check the thread before trying again.",
            "{n} commande(s) ont peut-être pris effet. Elles n'ont pas été renvoyées. Vérifie le fil avant de réessayer."
        )),
    }
}

/// Ce que l'arrêt demande.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopStep {
    Unavailable(String),
    /// Rien d'actif : l'arrêt se fait avec cette décision vide.
    Ready(StopDecision),
    /// Des travaux ou décisions : à confirmer, exactement ceux-là.
    Confirm(StopDecision),
}

pub fn stop_step(host: Option<&Result<HostStatus, String>>) -> StopStep {
    match host {
        None => StopStep::Unavailable(tr("The background service is not running.", "Le service en arrière-plan ne tourne pas.").into()),
        Some(Err(reason)) => StopStep::Unavailable(reason.clone()),
        Some(Ok(status)) => match StopDecision::of(status) {
            None => StopStep::Unavailable(work_line(status)),
            Some(decision) if decision.active.is_empty() && decision.blocking.is_empty() => StopStep::Ready(decision),
            Some(decision) => StopStep::Confirm(decision),
        },
    }
}

/// Le bouton qui confirme l'arrêt pendant des travaux.
pub fn stop_label(decision: &StopDecision) -> String {
    let turns = match decision.active.len() {
        0 => tr("Stop the service", "Arrêter le service").to_owned(),
        1 => tr("Stop 1 turn", "Arrêter 1 tour").to_owned(),
        n => tr_format!("Stop {n} turns", "Arrêter {n} tours"),
    };
    match decision.blocking.len() {
        0 if decision.active.is_empty() => turns,
        0 => tr_format!("{turns} and the service", "{turns} et le service"),
        1 => tr_format!("{turns}, leave 1 decision unanswered", "{turns}, laisser 1 décision sans réponse"),
        n => tr_format!("{turns}, leave {n} decisions unanswered", "{turns}, laisser {n} décisions sans réponse"),
    }
}

pub fn mode_change_note(change: ModeChange) -> Option<String> {
    (change == ModeChange::Deferred).then(|| {
        tr(
            "Saved. It applies once the harness running with this window stops. Quitting now still stops active turns.",
            "Enregistré. Le choix s'applique après l'arrêt du harness lié à cette fenêtre. Quitter maintenant arrête encore les tours en cours.",
        )
        .into()
    })
}

/// Le service peut-il être démarré depuis cette page ?
pub fn can_start(summary: &ServiceSummary) -> bool {
    summary.view.mode == Ok(Mode::Persistent)
        && summary.view.owner == Owner::Absent
        && summary.available
        && summary.view.incompatible.is_none()
        && !summary.bound_running
}

/// Ce que la section garde entre deux lectures.
#[derive(Default)]
pub struct ServiceState {
    read_number: u64,
    /// La page est à l'écran. Les réglages gardent sa vue quand ils se ferment.
    shown: bool,
    can_take_control: bool,
    writer_epoch: Option<u64>,
    pub summary: Option<Result<ServiceSummary, String>>,
    pub busy: bool,
    pub note: Option<(String, Level)>,
    pub confirm: Option<StopDecision>,
}

impl ServiceState {
    pub(super) fn shown(shown: bool) -> Self {
        Self { shown, ..Self::default() }
    }
}

type Pending<T> = std::pin::Pin<Box<dyn std::future::Future<Output = Result<T, String>> + Send>>;

/// Lance `f` sur le runtime de `Core` ; le futur rendu ne garde aucun emprunt.
fn on_runtime<T: Send + 'static>(core: Arc<Core>, f: impl FnOnce(Arc<Core>) -> Pending<T>) -> Pending<T> {
    let handle = core.runtime().spawn(f(Arc::clone(&core)));
    Box::pin(async move { handle.await.map_err(|e| e.to_string())? })
}

/// La page Application est-elle celle que montrent les réglages ouverts ?
pub(super) fn page_shown(cx: &mut gpui_kit::App) -> bool {
    let store = AgentsStore::global(cx).read(cx);
    store.view == View::Settings && store.settings_page == SettingsPage::Named(NamedPage::Harness)
}

impl HarnessPage {
    /// De retour à l'écran : l'état du service est relu, comme par « Actualiser ». La vue gardée
    /// pouvait encore offrir « Arrêter… » pour un service mort depuis.
    pub(super) fn track_shown(&mut self, cx: &mut Context<Self>) {
        let shown = page_shown(cx);
        let back = shown && !self.service.shown;
        self.service.shown = shown;
        let store = AgentsStore::global(cx);
        let store = store.read(cx);
        let connected = store.link == inser_agents::store::HarnessLink::Ready;
        let can_take_control = store.can_take_control();
        let writer = store.service_link.filter(|l| l.writer && store.read_only_service().is_none()).map(|_| store.epoch);
        let changed = self.service.writer_epoch != writer;
        if changed || self.service.can_take_control != can_take_control {
            self.service.writer_epoch = writer;
            self.service.can_take_control = can_take_control;
            cx.notify();
        }
        if (back || (shown && changed && writer.is_some())) && self.service.summary.is_some() && !self.service.busy {
            self.service.confirm = None;
            if connected && Self::real(cx) {
                self.read(cx);
            } else {
                self.read_service(cx);
            }
        }
    }

    pub(super) fn read_service(&mut self, cx: &mut Context<Self>) {
        self.service.read_number += 1;
        let number = self.service.read_number;
        let Some(core) = core_of(cx) else { return };
        let read = on_runtime(core, |c| Box::pin(async move { inser_core::harness::harness_service_summary(&c.harness).await }));
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                if number != this.service.read_number {
                    return;
                }
                if result.as_ref().is_ok_and(|s| s.view.mode == Ok(Mode::Persistent)
                    && s.view.owner == Owner::Absent && !s.bound_running)
                    && let Some(view) = &mut this.view
                {
                    view.running = false;
                    view.notice = None;
                }
                this.service.summary = Some(result);
                cx.notify();
            });
        })
        .detach();
    }

    fn after_service(&mut self, note: Option<(String, Level)>, cx: &mut Context<Self>) {
        self.service.busy = false;
        self.service.note = note;
        self.read_service(cx);
        cx.notify();
    }

    fn choose_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        let Some(core) = core_of(cx) else { return };
        if self.service.busy {
            return;
        }
        self.service.busy = true;
        self.service.note = None;
        cx.notify();
        let set = on_runtime(core, move |c| Box::pin(async move { inser_core::harness::harness_service_set_mode(&c.harness, mode).await }));
        cx.spawn(async move |this, cx| {
            let result = set.await;
            let _ = this.update(cx, |this, cx| {
                // Le service s'est arrêté avec son harness : celui de la fenêtre prend sa place.
                if mode == Mode::Bound && result.is_ok() && AgentsStore::global(cx).read(cx).link != HarnessLink::Ready {
                    inser_agents::harness::diagnostic::HarnessDiagnosticModel::retry(cx);
                }
                let note = match result {
                    Ok(change) => mode_change_note(change).map(|n| (n, Level::Warn)),
                    Err(e) => Some((tr_format!("Could not change the mode: {e}", "Changement de mode impossible : {e}"), Level::Error)),
                };
                this.after_service(note, cx);
            });
        })
        .detach();
    }

    fn start_service(&mut self, cx: &mut Context<Self>) {
        let Some(core) = core_of(cx) else { return };
        if self.service.busy {
            return;
        }
        self.service.busy = true;
        self.service.note = None;
        cx.notify();
        let start = on_runtime(core, |c| Box::pin(async move { inser_core::harness::harness_service_start(&c.harness).await }));
        cx.spawn(async move |this, cx| {
            let result = start.await;
            let _ = this.update(cx, |this, cx| {
                if result.is_ok() {
                    inser_agents::harness::diagnostic::HarnessDiagnosticModel::retry(cx);
                }
                let note = result.err().map(|e| (tr_format!("Could not start the service: {e}", "Démarrage du service impossible : {e}"), Level::Error));
                this.after_service(note, cx);
            });
        })
        .detach();
    }

    fn ask_stop(&mut self, cx: &mut Context<Self>) {
        let host = self.service.summary.as_ref().and_then(|s| s.as_ref().ok()).and_then(|s| s.host.as_ref());
        match stop_step(host) {
            StopStep::Unavailable(reason) => self.service.note = Some((reason, Level::Error)),
            StopStep::Ready(decision) => return self.stop_service(decision, cx),
            StopStep::Confirm(decision) => self.service.confirm = Some(decision),
        }
        cx.notify();
    }

    fn stop_service(&mut self, decision: StopDecision, cx: &mut Context<Self>) {
        let Some(core) = core_of(cx) else { return };
        self.service.confirm = None;
        self.service.busy = true;
        cx.notify();
        let stop = on_runtime(core, move |c| Box::pin(async move {
            inser_core::harness::harness_service_stop(&c.harness, decision).await
        }));
        cx.spawn(async move |this, cx| {
            let result = stop.await;
            if result.is_ok() {
                cx.background_executor().timer(std::time::Duration::from_millis(350)).await;
            }
            let _ = this.update(cx, |this, cx| {
                let note = result.err().map(|e| (tr_format!("Not stopped: {e}", "Non arrêté : {e}"), Level::Error));
                this.after_service(note, cx);
            });
        })
        .detach();
    }

    /// Les lignes de la section « Continuer après avoir quitté ».
    pub(super) fn service_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        #[cfg(target_os = "macos")]
        let store = AgentsStore::global(cx);
        #[cfg(target_os = "macos")]
        let can_take_control = store.read(cx).can_take_control();
        let t = *cx.tokens();
        let color = |level: Level| match level {
            Level::Muted => t.fg_muted,
            Level::Ok => t.fg_soft,
            Level::Warn => t.diag_warning,
            Level::Error => t.diag_error,
        };
        let small = |id: &'static str, s: String, level: Level| {
            div()
                .id(id)
                .role(Role::Status)
                .aria_label(s.clone())
                .mt(px(4.0))
                .text_role(typography::DESCRIPTION, cx)
                .text_color(color(level))
                .child(s)
        };
        let summary = match &self.service.summary {
            None => return vec![row().child(small("harness-service-loading", tr("Reading the background service…", "Lecture du service en arrière-plan…").into(), Level::Muted)).into_any_element()],
            Some(Err(e)) => return vec![row().child(small("harness-service-error", e.clone(), Level::Error)).into_any_element()],
            Some(Ok(summary)) => summary,
        };
        let busy = self.service.busy;
        #[cfg(target_os = "macos")]
        let take = can_take_control.then(|| {
            Button::new("harness-service-take-control")
                .label(tr("Take control", "Prendre la main"))
                .disabled(busy)
                .on_click(cx.listener(|this, _, _, cx| {
                    let task = AgentsStore::global(cx).update(cx, |s, cx| s.take_control(cx));
                    this.service.busy = true;
                    this.service.confirm = None;
                    cx.spawn(async move |this, cx| {
                        task.await;
                        let _ = this.update(cx, |this, cx| this.after_service(None, cx));
                    }).detach();
                    cx.notify();
                }))
        });
        #[cfg(not(target_os = "macos"))]
        let take: Option<AnyElement> = None;
        let choice = mode_choice(summary);
        let (host, level) = host_line(summary);
        let work = summary.host.as_ref().and_then(|h| h.as_ref().ok()).map(work_line);
        let status = summary.host.as_ref().and_then(|h| h.as_ref().ok());
        let (interrupted, effects) = status.map_or((summary.view.interrupted, &summary.view.uncertain), |s| (s.interrupted, &s.uncertain));
        let uncertain = uncertain_line(interrupted, effects).map(|mut line| {
            for effect in effects {
                line.push_str(&format!("\n#{} · {}", effect.generation, effect.method));
                if let Some(task) = &effect.task_id {
                    line.push_str(&format!(" · {task}"));
                }
            }
            line
        });
        #[cfg(target_os = "macos")]
        let acknowledge = status.filter(|s| uncertain.is_some() && s.commands_in_progress == 0).and_then(|seen| {
            let store = store.read(cx);
            let link = store.service_link?;
            if !link.writer || link.generation != seen.generation || store.read_only_service().is_some() { return None }
            let epoch = store.epoch;
            let seen = seen.clone();
            Some(Button::new("harness-service-reviewed")
                .label(tr("I checked these commands", "J’ai vérifié ces commandes"))
                .disabled(busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let task = AgentsStore::global(cx).update(cx, |s, cx| s.acknowledge_effects(epoch, seen.clone(), cx));
                    this.service.busy = true;
                    this.service.confirm = None;
                    cx.spawn(async move |this, cx| {
                        task.await;
                        let _ = this.update(cx, |this, cx| this.after_service(None, cx));
                    }).detach();
                    cx.notify();
                })))
        });
        #[cfg(not(target_os = "macos"))]
        let acknowledge: Option<AnyElement> = None;
        let failure = summary.view.last_failure.clone().filter(|_| summary.view.owner == Owner::Absent);
        let running = matches!(summary.view.owner, Owner::Running { .. });
        let source_switching = self.source.read(cx).switching;
        let mut rows = vec![row()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(div().text_color(t.fg).child(tr("When you quit Inser", "Quand tu quittes Inser")))
                    .child(small(
                        "harness-service-help",
                        tr(
                            "Keep running lets turns on the Kernel profile continue after you quit. Decisions wait for you: nothing is approved while you are away.",
                            "Continuer laisse les tours du profil Kernel se poursuivre après la fermeture. Les décisions t'attendent : rien n'est accepté en ton absence.",
                        )
                        .into(),
                        Level::Muted,
                    ))
                    .when_some(choice.note.clone(), |d, n| d.child(small("harness-service-mode-note", n, Level::Muted)))
                    .when(source_switching, |d| d.child(small("harness-service-mode-source", tr(
                        "The harness source is changing: choose once it is done.",
                        "La source du harness change : choisis une fois fini.",
                    ).into(), Level::Muted))),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .when(busy, |d| d.child(spin_icon("harness-service-spin", Lucide::LoaderCircle, 12.0, true)))
                    .child(segmented_enabled(
                        "harness-service-mode",
                        &choice.value,
                        vec![(Mode::Bound, mode_label(Mode::Bound).into()), (Mode::Persistent, mode_label(Mode::Persistent).into())],
                        choice.enabled && !busy && !source_switching,
                        {
                            let page = cx.entity().downgrade();
                            move |mode, _, cx| {
                                let _ = page.update(cx, |this, cx| this.choose_mode(mode, cx));
                            }
                        },
                    )),
            )
            .into_any_element()];

        let confirm = self.service.confirm.clone().map(|decision| {
            div()
                .mt(px(8.0))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(
                    Button::new("harness-service-stop-confirm")
                        .tone(Tone::Warn)
                        .label(stop_label(&decision))
                        .on_click(cx.listener(move |this, _, _, cx| this.stop_service(decision.clone(), cx))),
                )
                .child(
                    Button::new("harness-service-stop-cancel")
                        .tone(Tone::Ghost)
                        .label(tr("Cancel", "Annuler"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.service.confirm = None;
                            cx.notify();
                        })),
                )
        });
        let action: Option<AnyElement> = if running {
            Some(
                Button::new("harness-service-stop")
                    .disabled(busy || self.service.confirm.is_some())
                    .name(tr("Stop the background service", "Arrêter le service en arrière-plan"))
                    .label(tr("Stop…", "Arrêter…"))
                    .on_click(cx.listener(|this, _, _, cx| this.ask_stop(cx)))
                    .into_any_element(),
            )
        } else if can_start(summary) {
            Some(
                Button::new("harness-service-start")
                    .disabled(busy)
                    .name(tr("Start the background service", "Démarrer le service en arrière-plan"))
                    .label(tr("Start", "Démarrer"))
                    .on_click(cx.listener(|this, _, _, cx| this.start_service(cx)))
                    .into_any_element(),
            )
        } else {
            None
        };
        rows.push(
            row()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(div().text_color(t.fg).child(tr("Host", "Hôte")))
                        .child(small("harness-service-host", host, level))
                        .when_some(work, |d, w| d.child(small("harness-service-work", w, Level::Muted)))
                        .when_some(uncertain, |d, u| d.child(small("harness-service-uncertain", u, Level::Warn)))
                        .children(acknowledge)
                        .when_some(failure, |d, f| d.child(small("harness-service-failure", f, Level::Error)))
                        .when_some(self.service.note.clone(), |d, (n, level)| d.child(small("harness-service-note", n, level)))
                        .when_some(confirm, |d, c| d.child(c)),
                )
                .child(div().flex_none().flex().items_center().gap(px(4.0)).child(
                    Button::new("harness-service-refresh")
                        .disabled(busy)
                        .name(tr("Refresh the host status", "Actualiser l’état de l’hôte"))
                        .label(tr("Refresh", "Actualiser"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.service.confirm = None;
                            this.read_service(cx);
                        })),
                ).children(take).children(action))
                .into_any_element(),
        );
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

    /// US65 (recette RC65D-A01) : les réglages refermés sur Application puis rouverts gardent la
    /// vue ; l'état du service y est relu une fois, et pas à chaque autre changement du store.
    #[gpui_kit::test]
    fn l_etat_du_service_est_relu_quand_la_page_revient(cx: &mut TestAppContext) {
        let store = crate::test_support::fresh(cx);
        let application = SettingsPage::Named(NamedPage::Harness);
        store.update(cx, |s, cx| s.open_settings(Some(application.clone()), cx));
        let (page, cx) = cx.add_window_view(HarnessPage::new);
        page.update(cx, |p, _| {
            p.service.summary = Some(Ok(summary(Ok(Mode::Persistent), Owner::Absent)));
            p.service.confirm = None;
        });
        let reads = |cx: &mut gpui_kit::VisualTestContext| page.read_with(cx, |p, _| p.service.read_number);
        let first = reads(cx);
        store.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert_eq!(reads(cx), first, "déjà à l'écran : rien à relire");
        store.update(cx, |s, cx| s.close_settings(cx));
        cx.run_until_parked();
        assert_eq!(reads(cx), first, "hors de l'écran : aucune lecture");
        store.update(cx, |s, cx| s.open_settings(Some(application.clone()), cx));
        cx.run_until_parked();
        assert_eq!(reads(cx), first + 1, "de retour : une relecture");
        store.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert_eq!(reads(cx), first + 1);
    }
    use inser_core::harness::service::{Cause, ServiceView};
    use inser_core::i18n::{Language, with_language};

    fn summary(mode: Result<Mode, String>, owner: Owner) -> ServiceSummary {
        ServiceSummary {
            view: ServiceView { incompatible: None, mode, owner, interrupted: None, uncertain: Vec::new(), last_failure: None, stopped: false },
            available: true,
            bound_running: false,
            host: None,
        }
    }

    fn status(active: Option<Vec<&str>>, blocking: Option<Vec<&str>>) -> HostStatus {
        let ids = |v: Option<Vec<&str>>| v.map(|v| v.into_iter().map(str::to_owned).collect());
        HostStatus {
            revision: 1,
            service_version: 1,
            generation: 2,
            pid: 1,
            clients: 2,
            writer_attached: true,
            cursor: 9,
            active: ids(active),
            blocking: ids(blocking),
            commands_in_progress: 0,
            interrupted: None,
            uncertain: Vec::new(),
        }
    }

    #[test]
    fn the_mode_is_an_explicit_choice_that_never_hides_a_running_service() {
        // Profil ordinaire : lié, et le choix est offert quand l'application sert la commande.
        let bound = summary(Ok(Mode::Bound), Owner::Absent);
        assert_eq!(mode_choice(&bound), ModeChoice { value: Mode::Bound, enabled: true, note: None });
        // Sans commande dédiée ou sur un poste incompatible : rien à choisir, l'effet est dit.
        let mut unavailable = bound.clone();
        unavailable.available = false;
        let choice = mode_choice(&unavailable);
        assert!(!choice.enabled && choice.note.unwrap().contains("Quitting stops active turns"));
        let mut incompatible = bound.clone();
        incompatible.view.incompatible = Some("macOS only".into());
        assert_eq!(mode_choice(&incompatible).note.as_deref(), Some("macOS only"));
        // Un service qui tourne : pas de retour au mode lié sans arrêt.
        let running = summary(Ok(Mode::Persistent), Owner::Running { generation: 1, pid: 3 });
        let choice = mode_choice(&running);
        assert!(!choice.enabled && choice.value == Mode::Persistent);
        // Un choix illisible : montré lié, verrouillé, avec la raison.
        let unreadable = summary(Err("mode.json is unreadable".into()), Owner::Absent);
        assert_eq!(mode_choice(&unreadable), ModeChoice { value: Mode::Bound, enabled: false, note: Some("mode.json is unreadable".into()) });
        // Revenir au mode lié reste possible quand le service est arrêté, même sans commande dédiée.
        let mut stopped = summary(Ok(Mode::Persistent), Owner::Absent);
        stopped.available = false;
        assert!(mode_choice(&stopped).enabled);
    }

    #[test]
    fn the_host_and_its_work_are_described_in_both_languages() {
        assert_eq!(host_line(&summary(Ok(Mode::Bound), Owner::Absent)).1, Level::Muted);
        let mut running = summary(Ok(Mode::Persistent), Owner::Running { generation: 2, pid: 3 });
        running.host = Some(Ok(status(Some(vec!["t7"]), Some(vec!["c1"]))));
        let (line, level) = host_line(&running);
        assert_eq!(level, Level::Ok);
        assert!(line.contains("start 2") && line.contains("2 windows attached"), "{line}");
        assert_eq!(work_line(&status(Some(vec!["t7"]), Some(vec!["c1"]))), "1 active turn · 1 decision waiting for you.");
        assert!(work_line(&status(None, None)).contains("Stopping is refused"));
        with_language(Language::French, || {
            assert!(host_line(&running).0.contains("fenêtres rattachées"));
            assert_eq!(work_line(&status(Some(vec![]), Some(vec![]))), "Aucun tour actif ni décision en attente.");
            assert!(host_line(&summary(Ok(Mode::Persistent), Owner::Absent)).0.starts_with("Service en arrière-plan arrêté"));
        });
        let (line, level) = host_line(&summary(Ok(Mode::Persistent), Owner::Indeterminate("verrou illisible.".into())));
        assert_eq!(level, Level::Error);
        assert!(line.contains("Nothing starts"));
        // Arrêté par l'utilisateur : dit comme tel, et toujours démarrable à la main.
        let mut stopped = summary(Ok(Mode::Persistent), Owner::Absent);
        stopped.view.stopped = true;
        assert!(host_line(&stopped).0.starts_with("You stopped the background service.") && can_start(&stopped));
        let mut deferred = summary(Ok(Mode::Persistent), Owner::Absent);
        deferred.bound_running = true;
        assert!(host_line(&deferred).0.contains("quitting now stops active turns"));
        assert!(!can_start(&deferred));
    }

    /// Le service arrêté, « S'arrêter avec Inser » relance le harness de la fenêtre sans autre geste.
    #[gpui_kit::test]
    fn revenir_au_mode_lie_relance_le_harness(cx: &mut TestAppContext) {
        use inser_agents::store::HarnessLink;
        cx.executor().allow_parking();
        let store = crate::test_support::fresh(cx);
        store.update(cx, |s, _| s.link = HarnessLink::Lost { reason: "service arrêté".into(), attempts: None });
        let (page, cx) = cx.add_window_view(HarnessPage::new);
        let root = tempfile::tempdir().unwrap();
        let core = Core::new(inser_core::Paths { data_dir: Some(root.path().join("data")), local_data_dir: Some(root.path().join("local")) }).unwrap();
        cx.update(|_, cx| cx.set_global(inser_ui::core::CoreHandle(Arc::new(core))));
        page.update(cx, |p, cx| p.choose_mode(Mode::Bound, cx));
        for _ in 0..500 {
            cx.run_until_parked();
            if store.read_with(cx, |s, _| s.link == HarnessLink::Ready) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(store.read_with(cx, |s, _| s.link.clone()), HarnessLink::Ready);
        assert!(page.read_with(cx, |p, _| p.service.note.is_none()));
    }

    #[cfg(target_os = "macos")]
    #[gpui_kit::test]
    fn gtr_reconnaissance_explicite(cx: &mut TestAppContext) {
        use gpui_kit::{AppContext as _, Entity, Render, Window, test::TestWindowExt as _};
        use inser_agents::store::HarnessLink;
        struct Section(Entity<HarnessPage>);
        impl Render for Section {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div().children(self.0.update(cx, |page, cx| page.service_rows(cx)))
            }
        }
        let store = crate::test_support::fresh(cx);
        let (_, cx) = cx.add_window_view(|window, cx| Section(cx.new(|cx| {
            let mut page = HarnessPage::new(window, cx);
            let mut view = summary(Ok(Mode::Persistent), Owner::Running { pid: 1, generation: 2 });
            let mut seen = status(Some(vec![]), Some(vec![]));
            seen.uncertain.push(Uncertain {
                generation: 1, method: "harness_send".into(), task_id: Some("t7".into()), cause: Cause::HostInterrupted,
            });
            view.host = Some(Ok(seen));
            page.service.summary = Some(Ok(view));
            page
        })));
        for (language, label) in [(Language::English, "I checked these commands"), (Language::French, "J’ai vérifié ces commandes")] {
            with_language(language, || {
                for (writer, ready) in [(false, true), (true, false), (true, true)] {
                    store.update(cx, |s, _| {
                        s.link = if ready { HarnessLink::Ready } else { HarnessLink::Connecting { attempt: 1 } };
                        s.service_link = Some(inser_core::harness::service::Connection {
                            writer, generation: 2, cursor: 9, interrupted: true, uncertain: 1,
                        });
                    });
                    cx.update(|w, cx| {
                        w.render_frame(cx);
                        let button = w.try_find("harness-service-reviewed");
                        assert_eq!(button.as_ref().and_then(|b| b.label()), (ready && writer).then_some(label));
                    });
                }
            });
        }
    }

    #[test]
    fn uncertain_effects_stay_visible() {
        assert_eq!(uncertain_line(None, &[]), None);
        assert!(uncertain_line(Some(1), &[]).unwrap().contains("without a clean shutdown"));
        let one = Uncertain { generation: 1, method: "harness_send".into(), task_id: Some("t7".into()), cause: Cause::HostInterrupted };
        let line = uncertain_line(Some(1), &[one]).unwrap();
        assert!(line.contains("1 command(s)") && line.contains("not resent"), "{line}");
    }

    #[test]
    fn stopping_asks_for_a_decision_on_the_work_seen() {
        assert!(matches!(stop_step(None), StopStep::Unavailable(_)));
        assert!(matches!(stop_step(Some(&Err("muet".into()))), StopStep::Unavailable(r) if r == "muet"));
        assert!(matches!(stop_step(Some(&Ok(status(None, Some(vec![]))))), StopStep::Unavailable(_)));
        assert_eq!(stop_step(Some(&Ok(status(Some(vec![]), Some(vec![]))))), StopStep::Ready(StopDecision { revision: 1, generation: 2, ..StopDecision::default() }));
        let StopStep::Confirm(decision) = stop_step(Some(&Ok(status(Some(vec!["t7"]), Some(vec!["c1"]))))) else { panic!() };
        assert_eq!((decision.active.clone(), decision.blocking.clone()), (vec!["t7".to_owned()], vec!["c1".to_owned()]));
        assert_eq!(stop_label(&decision), "Stop 1 turn, leave 1 decision unanswered");
        with_language(Language::French, || {
            assert_eq!(stop_label(&decision), "Arrêter 1 tour, laisser 1 décision sans réponse");
            let mut other = decision.clone();
            other.active.push("t8".into());
            other.blocking.push("c2".into());
            assert_eq!(stop_label(&other), "Arrêter 2 tours, laisser 2 décisions sans réponse");
        });
        assert_eq!(mode_change_note(ModeChange::Applied), None);
        assert!(mode_change_note(ModeChange::Deferred).unwrap().contains("Quitting now still stops"));
    }
}

#[cfg(all(test, target_os = "macos"))]
mod four_clients;
