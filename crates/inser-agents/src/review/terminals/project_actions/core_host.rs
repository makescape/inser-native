//! US20 · L'hôte réel des actions de projet : `inser_core::backend::project_actions`, sur le
//! runtime de `Core`. Lecture de la définition de la copie, revérification juste avant le départ
//! (empreinte approuvée, dossier, programme), lancement sans shell, arrêt du seul enfant détenu,
//! identité d'un processus après réouverture. Sans `Core` dans la fenêtre, tout est refusé.
//!
//! Inscrit par [`install_core_host`], que l'application appelle à l'initialisation, hors harness
//! simulé.

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use futures::FutureExt as _;
use futures::channel::mpsc;
use futures::future::LocalBoxFuture;
use gpui_kit::App;
use inser_core::backend::project_actions as core;
use inser_core::i18n::tr;

use super::{ActionHost, ActionSpec, EndKind, Finish, HostEvent, LaunchRequest, Loaded, ProbeState, ProjectActions, Started, StepKind, StepTrigger, unavailable};

type Running = Arc<Mutex<HashMap<String, core::RunningAction>>>;

/// Les exécutions détenues par cette fenêtre, par `run_id`. Lâchées (fermeture de l'app), elles
/// s'arrêtent : arrêt poli du groupe, puis forcé après la grâce.
#[derive(Default)]
pub struct CoreActionHost {
    running: Running,
}

impl CoreActionHost {
    /// Exécutions encore détenues (diagnostic, tests).
    pub fn held(&self) -> usize {
        self.running.lock().map(|m| m.len()).unwrap_or(0)
    }
}

struct Sink {
    tx: mpsc::UnboundedSender<HostEvent>,
    run_id: String,
    running: Running,
}

impl core::ActionSink for Sink {
    fn started(&self, _: Option<u32>, _: Option<i64>) {}

    fn output(&self, _: core::Stream, data: &[u8]) {
        // Sortie vivante expurgée avant d'atteindre la vue (heuristique, par morceau).
        let _ = self.tx.unbounded_send(HostEvent::Output(core::redact(&String::from_utf8_lossy(data))));
    }

    fn finished(&self, o: core::ActionOutcome) {
        let end = match o.ending {
            core::Ending::Exited => EndKind::Exited,
            core::Ending::TimedOut => EndKind::TimedOut,
            core::Ending::Stopped => EndKind::Stopped,
            core::Ending::Signaled => EndKind::Signaled,
        };
        if let Ok(mut m) = self.running.lock() {
            m.remove(&self.run_id);
        }
        let _ = self.tx.unbounded_send(HostEvent::Finished(Finish::from_end(end, o.code, o.duration_ms, o.output, o.truncated)));
    }
}

/// Une définition validée par `inser-core`, telle que la logique la suit.
pub fn spec_of(a: &core::ActionDef) -> ActionSpec {
    ActionSpec {
        id: a.id.clone(),
        label: a.label.clone(),
        kind: match a.kind {
            core::ActionKind::Setup => StepKind::Setup,
            core::ActionKind::Run => StepKind::Run,
            core::ActionKind::Test => StepKind::Test,
            core::ActionKind::Cleanup => StepKind::Cleanup,
        },
        trigger: match a.trigger {
            core::Trigger::Manual => StepTrigger::Manual,
            core::Trigger::Create => StepTrigger::Create,
            core::Trigger::Close => StepTrigger::Close,
        },
        depends_on: a.depends_on.clone(),
        fingerprint: a.fingerprint(),
        command: a.command_line(),
        cwd: a.cwd.clone(),
        timeout_secs: a.timeout_secs,
    }
}

fn no_core() -> LocalBoxFuture<'static, Result<Loaded, String>> {
    futures::future::ready(Err(unavailable())).boxed_local()
}

impl ActionHost for CoreActionHost {
    fn load(&self, project: String, copy: String, cx: &App) -> LocalBoxFuture<'static, Result<Loaded, String>> {
        if cx.try_global::<inser_ui::core::CoreHandle>().is_none() {
            return no_core();
        }
        inser_ui::core::run(cx, move |_| async move {
            let p = core::canonical_root(Path::new(&project)).map_err(|e| e.to_string())?;
            let c = core::canonical_root(Path::new(&copy)).map_err(|e| e.to_string())?;
            let (specs, absent, error) = match core::read_definitions(&c) {
                Ok(Some(d)) => (d.actions.iter().map(spec_of).collect(), false, None),
                Ok(None) => (vec![], true, None),
                Err(e) => (vec![], false, Some(e.to_string())),
            };
            Ok(Loaded { project: p.display().to_string(), copy: c.display().to_string(), specs, absent, error })
        })
        .boxed_local()
    }

    fn start(&self, launch: LaunchRequest, events: mpsc::UnboundedSender<HostEvent>, cx: &App) -> LocalBoxFuture<'static, Result<Started, String>> {
        if cx.try_global::<inser_ui::core::CoreHandle>().is_none() {
            return futures::future::ready(Err(unavailable())).boxed_local();
        }
        let running = self.running.clone();
        inser_ui::core::run(cx, move |_| async move {
            // Revérification juste avant le départ : toute erreur garantit qu'aucun processus
            // n'est parti.
            let verified = core::verify_launch(Path::new(&launch.copy), &launch.action_id, &launch.fingerprint).map_err(|e| e.to_string())?;
            let sink = Arc::new(Sink { tx: events, run_id: launch.run_id.clone(), running: running.clone() });
            let run = core::start(verified, sink).map_err(|e| e.to_string())?;
            let started = Started { pid: run.pid(), marker: run.marker() };
            let mut held = running.lock().map_err(|e| e.to_string())?;
            // Une fin très rapide a pu passer avant l'inscription : rien à garder alors.
            if !run.finished() {
                held.insert(launch.run_id, run);
            }
            Ok(started)
        })
        .boxed_local()
    }

    fn stop(&self, run_id: &str) -> bool {
        self.running.lock().ok().and_then(|m| m.get(run_id).map(|r| r.stop())).is_some()
    }

    fn probe(&self, pid: u32, marker: i64) -> ProbeState {
        match core::probe(pid, marker) {
            core::Probe::Alive => ProbeState::Alive,
            core::Probe::Gone => ProbeState::Gone,
            core::Probe::Unknown => ProbeState::Unknown,
        }
    }

    fn stop_found(&self, pid: u32, marker: i64) -> Result<(), String> {
        core::stop_found(pid, marker).map_err(|e| e.to_string())
    }
}

/// Inscrit l'hôte réel sur le store global des actions de projet. À appeler par `inser-app` à
/// l'initialisation, après `CoreHandle::init` et `inser_agents::init`, hors harness simulé.
/// Refusé (rien n'est inscrit) sans `Core` ou sur le harness simulé.
pub fn install_core_host(cx: &mut App) -> Result<(), String> {
    if cx.try_global::<inser_ui::core::CoreHandle>().is_none() {
        return Err(unavailable());
    }
    if crate::harness::harness_client(cx).mock().is_some() {
        return Err(tr(
            "Project actions never run real commands on the simulated harness.",
            "Les actions du projet ne lancent jamais de vraies commandes avec le harness simulé.",
        )
        .into());
    }
    let actions = ProjectActions::global(cx);
    actions.update(cx, |a, _| a.set_host(Rc::new(CoreActionHost::default())));
    Ok(())
}

#[cfg(test)]
#[path = "core_host_tests.rs"]
mod tests;
