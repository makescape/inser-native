//! Un fil Linux indépendant du choix du harness local. La cible mémorisée ne provoque
//! aucune connexion et les brouillons restent en mémoire, chacun sur sa cible.
use super::core_of;
use super::super::providers::Fields;
use gpui_kit::{App, Context, Task, Window, component::input::InputEvent};
use inser_agents::harness::{HarnessFuture, ssh::{self, HarnessKind, Phase, Session, Target, View}};
use inser_agents::persist::storage;
use std::{collections::HashMap, time::Duration};

mod render;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Read,
    Submit,
    Stop,
    Reset,
}

#[derive(Clone, Copy)]
struct Capabilities {
    account: bool,
    stop_turn: bool,
}

fn allowed(action: Action, phase: Phase, capabilities: Capabilities, stale: bool) -> bool {
    if stale { return action == Action::Read; }
    match action {
        Action::Read => true,
        Action::Submit => capabilities.account && matches!(phase, Phase::Empty | Phase::Idle | Phase::Resumable),
        Action::Stop => capabilities.account && capabilities.stop_turn && matches!(phase, Phase::Running | Phase::Waiting),
        Action::Reset => matches!(phase, Phase::Failed | Phase::Closed | Phase::Resumable),
    }
}

fn follow(phase: Phase) -> bool {
    matches!(phase, Phase::Running | Phase::Starting)
}

fn valid_message(text: &str) -> bool {
    ssh::message_error(text).is_none()
}

struct Attempt {
    id: String,
    text: String,
}

impl Attempt {
    fn confirmed(&self, accepted: Option<&str>, current: &str) -> bool {
        accepted == Some(self.id.as_str()) && self.text == current
    }
}

/// Une seule entité par fenêtre et par profil, même si on change de rubrique.
pub(crate) struct Ssh {
    expanded: bool,
    loaded: bool,
    fields: Fields,
    saved: Option<Target>,
    kind: HarnessKind,
    engine: &'static str,
    session: Option<Session>,
    view: View,
    pending: HashMap<String, Attempt>,
    busy: bool,
    action: Option<Action>,
    stale: bool,
    error: Option<String>,
    job: Option<Task<()>>,
    timer: Option<Task<()>>,
}

impl Default for Ssh {
    fn default() -> Self {
        Self {
            expanded: false, loaded: false, fields: Fields::new(), saved: None, kind: HarnessKind::Kernel,
            engine: "codex", session: None, view: View::default(), pending: HashMap::new(),
            busy: false, action: None, stale: false, error: None, job: None, timer: None,
        }
    }
}

impl Drop for Ssh {
    fn drop(&mut self) {
        if let Some(session) = self.session.take() { session.disconnect(); }
    }
}

fn draft(target: &Target) -> String {
    format!("draft-{}", target.slot())
}

impl Ssh {
    fn target(&self, cx: &App) -> Target {
        let read = |key| self.fields.value(key, cx).trim().to_owned();
        Target {
            destination: read("destination"), package: read("package"),
            manifest_sha256: read("digest").to_ascii_lowercase(), project: read("project"),
            kind: self.kind, engine: self.engine.into(),
        }
    }

    fn can(&self, action: Action) -> bool {
        !self.busy && self.session.as_ref().is_some_and(|session| {
            let capabilities = Capabilities {
                account: session.account_ready(),
                stop_turn: session.can_stop_turn(),
            };
            allowed(action, self.view.phase, capabilities, self.stale)
        })
    }

    fn acknowledge(&mut self, window: &mut Window, cx: &mut App) {
        let Some(session) = &self.session else { return };
        let key = draft(session.target());
        if let Some(attempt) = self.pending.get(&key)
            && self.view.accepted.as_deref() == Some(attempt.id.as_str())
        {
            if attempt.confirmed(self.view.accepted.as_deref(), &self.fields.value(&key, cx)) {
                self.fields.set(&key, "", window, cx);
            }
            self.pending.remove(&key);
        }
    }
}

impl Ssh {
    fn ssh_open(&mut self, cx: &mut Context<Self>) {
        self.expanded = true;
        // Replier puis déplier ne doit pas faire revenir le moteur de la
        // préférence enregistrée sur une autre cible en cours de saisie.
        if self.loaded {
            cx.notify();
            return;
        }
        self.loaded = true;
        match ssh::remembered(&storage(cx)) {
            Ok(saved) => {
                if let Some(target) = &saved {
                    self.kind = target.kind;
                    self.engine = match target.engine.as_str() {
                        "claude" => "claude", "opencode" => "opencode", _ => "codex",
                    };
                }
                self.saved = saved;
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }

    fn ssh_edited(&mut self, key: &str, ev: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Change => {
                if self.session.is_none() { self.error = None; }
                cx.notify();
            }
            InputEvent::PressEnter { .. } if self.session.as_ref().is_some_and(|s| draft(s.target()) == key) => {
                self.ssh_act(Action::Submit, window, cx);
            }
            _ => {}
        }
    }

    fn ssh_save(&mut self, cx: &mut Context<Self>) {
        let Some(session) = &self.session else { return };
        let target = session.target().clone();
        let wanted = self.saved.as_ref() != Some(&target);
        let result = if wanted { ssh::remember(&storage(cx), &target) } else { ssh::forget(&storage(cx)) };
        match result {
            Ok(()) => self.saved = wanted.then_some(target),
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }

    fn ssh_close(&mut self, cx: &mut Context<Self>) {
        self.timer = None;
        self.job = None;
        if let Some(session) = self.session.take() { session.disconnect(); }
        self.busy = false;
        self.action = None;
        self.view = View::default();
        self.stale = false;
        self.error = None;
        cx.notify();
    }

    fn ssh_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.session.is_some() { return; }
        let Some(core) = core_of(cx) else { return };
        let target = self.target(cx);
        if let Err(error) = target.validate() {
            self.error = Some(error);
            cx.notify();
            return;
        }
        self.error = None;
        self.busy = true;
        self.stale = true;
        cx.notify();
        let connect = Session::connect(core, storage(cx), target);
        self.job = Some(cx.spawn_in(window, async move |this, cx| {
            let result = connect.await;
            let _ = this.update_in(cx, |page, window, cx| {
                page.busy = false;
                match result {
                    Ok(session) => {
                        page.session = Some(session);
                        page.ssh_act(Action::Read, window, cx);
                    }
                    Err(error) => page.error = Some(error),
                }
                cx.notify();
            });
        }));
    }

    fn ssh_act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can(action) { return; }
        let Some(session) = self.session.as_ref() else { return };
        let request: HarnessFuture<View> = match action {
            Action::Read => session.read(),
            Action::Stop => session.stop(),
            Action::Reset => session.reset(),
            Action::Submit => {
                let key = draft(session.target());
                let text = self.fields.value(&key, cx);
                if !valid_message(&text) { return; }
                let (id, result) = if self.view.phase == Phase::Resumable {
                    session.resume_after_turn(text.clone())
                } else {
                    session.submit(text.clone(), self.view.phase == Phase::Empty)
                };
                self.pending.insert(key, Attempt { id, text });
                result
            }
        };
        self.timer = None;
        self.action = Some(action);
        self.busy = true;
        self.error = None;
        cx.notify();
        self.job = Some(cx.spawn_in(window, async move |this, cx| {
            let result = request.await;
            let _ = this.update_in(cx, |page, window, cx| {
                page.busy = false;
                page.action = None;
                page.stale = result.is_err();
                match result {
                    Err(error) => page.error = Some(error),
                    Ok(view) => {
                        page.view = view;
                        page.acknowledge(window, cx);
                        if follow(page.view.phase) {
                            page.timer = Some(cx.spawn_in(window, async move |this, cx| {
                                smol::Timer::after(Duration::from_secs(2)).await;
                                let _ = this.update_in(cx, |page, window, cx| page.ssh_act(Action::Read, window, cx));
                            }));
                        }
                    }
                }
                cx.notify();
            });
        }));
    }
}
