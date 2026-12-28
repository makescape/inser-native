//! Haut de la page « Développement » (`settings/DevStatus.tsx`, lot 5, AC-5.3) : l'état du
//! harness (`harness_status` : disponibilité, version, isolation, Python, dossier de données) et
//! les noyaux Python actifs (`harness_kernels` : les tâches dont le processus tourne maintenant).
//! Relus toutes les 2 s tant que la page est affichée (la vue vit avec la page). Un harness sans
//! `harness_kernels` le dit, sans bouton.

use std::time::Duration;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, Context, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription, Task, Window,
    div, px,
};
use gpui_kit::{InteractiveElement as _, StatefulInteractiveElement as _};
use inser_agents::harness::{HarnessStatus, harness_client};
use inser_agents::harness::core::HarnessKind;
use super::harness::host_version;
use inser_agents::settings::follow::{engine_sandbox_state_for_rpc, sandbox_name, unavailable};
use inser_agents::settings::session_link::{open_task, task_info};
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::settings_ui::{Button, Tone, failed, group, pending, row, section};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::typography::{self, Typography as _};

use crate::roles;

/// Intervalle de relecture.
pub const REFRESH: Duration = Duration::from_millis(2000);

/// Une lecture : la dernière valeur reçue, le dernier refus, méthode absente du harness.
#[derive(Debug, Clone, PartialEq)]
pub struct Read<T> {
    pub value: Option<T>,
    pub error: Option<String>,
    pub missing: bool,
}

impl<T> Default for Read<T> {
    fn default() -> Self {
        Self { value: None, error: None, missing: false }
    }
}

impl<T> Read<T> {
    /// Applique une réponse : la valeur remplace tout ; un refus garde la valeur précédente.
    /// `method` : une méthode inconnue du harness rend `missing`.
    pub fn apply(&mut self, result: Result<T, String>, method: Option<&str>) {
        match result {
            Ok(v) => *self = Self { value: Some(v), error: None, missing: false },
            Err(e) => {
                self.missing = method.is_some_and(|m| unavailable(&e, m));
                self.error = Some(e);
            }
        }
    }
}

pub struct DevStatus {
    store: Entity<AgentsStore>,
    status: Read<HarnessStatus>,
    settings: Read<HarnessStatus>,
    generation: u64,
    kernels: Read<Vec<String>>,
    reading: bool,
    connected: bool,
    /// La fenêtre de la page : on ne relit que lorsqu'elle est active (`visibilityState`).
    window: AnyWindowHandle,
    _timer: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl DevStatus {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let subscriptions = vec![
            cx.observe(&store, |this, store, cx| {
                let connected = store.read(cx).connected;
                if connected != this.connected {
                    this.connected = connected;
                    this.restart(cx);
                }
                cx.notify();
            }),
            // De retour au premier plan : relue tout de suite.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() && this.connected {
                    this.read(cx);
                }
            }),
        ];
        let connected = store.read(cx).connected;
        let mut this = Self {
            store,
            status: Read::default(),
            settings: Read::default(),
            generation: 0,
            kernels: Read::default(),
            reading: false,
            connected,
            window: window.window_handle(),
            _timer: None,
            _subscriptions: subscriptions,
        };
        this.restart(cx);
        this
    }

    /// La première lecture est arrivée : la section a sa hauteur, ce qui la suit ne bougera plus.
    pub(super) fn settled(&self) -> bool {
        !self.connected || self.status.value.is_some() || self.status.error.is_some()
    }

    /// Lit tout de suite, puis toutes les 2 s, tant que le harness est joint.
    fn restart(&mut self, cx: &mut Context<Self>) {
        self._timer = None;
        self.generation = self.generation.wrapping_add(1);
        self.reading = false;
        self.status = Read::default();
        self.settings = Read::default();
        self.kernels = Read::default();
        if !self.connected {
            return;
        }
        self.read(cx);
        let window = self.window;
        self._timer = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH).await;
                // Fenêtre en arrière-plan ou réduite : pas de relecture.
                let active = window.update(cx, |_, window, _| window.is_window_active()).unwrap_or(false);
                if this.update(cx, |this, cx| if active { this.read(cx) }).is_err() {
                    break;
                }
            }
        }));
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        if self.reading || !self.connected {
            return;
        }
        let generation = self.generation;
        self.reading = true;
        let client = harness_client(cx);
        let status = client.harness_status();
        let kernels = client.kernels();
        cx.spawn(async move |this, cx| {
            let (s, k) = futures::join!(status, kernels);
            // Sous Bash, le Kernel des réglages a sa propre version et son propre profil.
            let settings = if s.as_ref().is_ok_and(HarnessStatus::is_bash) {
                Some(client.settings_status().await.and_then(|v| {
                    if v.available && !v.is_bash() {
                        Ok(v)
                    } else {
                        Err(v.reason.unwrap_or_else(|| tr("Kernel unavailable", "Kernel indisponible").into()))
                    }
                }))
            } else {
                None
            };
            this.update(cx, |this, cx| {
                if generation != this.generation {
                    return;
                }
                this.reading = false;
                if !client.same(&harness_client(cx)) {
                    this.restart(cx);
                    return;
                }
                if s.is_ok() {
                    this.settings = Read::default();
                }
                if let Some(result) = settings {
                    this.settings.apply(result, None);
                }
                this.status.apply(s, None);
                this.kernels.apply(k, Some("harness_kernels"));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn line(label: &'static str, mono: bool, value: impl IntoElement, cx: &App) -> AnyElement {
        let t = cx.tokens();
        row()
            .min_h(px(40.0))
            .child(div().w(px(112.0)).flex_none().text_role(typography::LABEL, cx).text_color(t.fg_muted).child(label))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .when(mono, |d| d.text_role(roles::MONO, cx).text_color(t.fg_soft))
                    .when(!mono, |d| d.text_role(typography::LABEL, cx).text_color(t.fg))
                    .child(value),
            )
            .into_any_element()
    }
}

/// « Réessayer » : relit tout de suite.
fn retry(cx: &mut Context<DevStatus>) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
    cx.listener(|this: &mut DevStatus, _, _, cx| this.read(cx))
}

impl Render for DevStatus {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let connected = self.connected;

        let mut status_rows: Vec<AnyElement> = Vec::new();
        match &self.status.value {
            None => status_rows.push(match &self.status.error {
                Some(e) => failed("dev-status-retry", tr("Could not read status", "État illisible"), e, retry(cx), cx),
                None => pending(if connected { tr("Loading status…", "Lecture de l'état…") } else { tr("No connection to the harness.", "Le harness n'est pas joint.") }, cx),
            }),
            Some(v) => {
                let available: AnyElement = if v.available {
                    div().text_color(t.fg).child(tr("Available", "Disponible")).into_any_element()
                } else {
                    let reason = v.reason.as_deref().map(|r| tr_format!(": {r}", " : {r}")).unwrap_or_default();
                    div()
                        .id("dev-status-unavailable")
                        .role(gpui_kit::Role::Label)
                        .aria_label(tr_format!("Unavailable{reason}", "Indisponible{reason}"))
                        .text_color(t.diag_error)
                        .child(tr_format!("Unavailable{reason}", "Indisponible{reason}"))
                        .into_any_element()
                };
                status_rows.push(Self::line(tr("Availability", "Disponibilité"), false, available, cx));
                let kind = if v.is_bash() { HarnessKind::Bash } else { HarnessKind::Kernel };
                status_rows.push(Self::line("Sessions", true, host_version(kind, Some(&v.version), v.rpc_protocol), cx));
                if let Some(sandbox) = &v.sandbox {
                    let name = if sandbox.is_empty() { tr("Unknown", "Inconnue").to_string() } else { sandbox_name(sandbox) };
                    status_rows.push(Self::line(tr("Isolation", "Isolation"), false, name, cx));
                }
                if let Some(on) = v.engine_sandbox {
                    status_rows.push(Self::line(tr("Engines", "Moteurs"), false, engine_sandbox_state_for_rpc(on, v.engine_sandbox_source.as_deref(), v.rpc_protocol), cx));
                }
                if let Some(python) = &v.python {
                    let python = if python.is_empty() { tr("No interpreter", "Aucun interpréteur").to_string() } else { python.clone() };
                    status_rows.push(Self::line("Python", true, python, cx));
                }
                status_rows.push(Self::line(tr("Data", "Données"), true, v.data_dir.clone().unwrap_or_else(|| tr("Unknown", "Inconnu").into()), cx));
                if v.is_bash() {
                    if let Some(kernel) = &self.settings.value {
                        let version = host_version(HarnessKind::Kernel, Some(&kernel.version), kernel.rpc_protocol);
                        status_rows.push(Self::line(tr("Settings", "Réglages"), true, version, cx));
                        if let Some(dir) = &kernel.data_dir {
                            status_rows.push(Self::line(tr("Kernel data", "Données Kernel"), true, dir.clone(), cx));
                        }
                    } else if let Some(e) = &self.settings.error {
                        status_rows.push(failed("dev-settings-retry", tr("Kernel settings unavailable", "Réglages du Kernel indisponibles"), e, retry(cx), cx));
                    }
                }
                if let Some(e) = &self.status.error {
                    status_rows.push(failed("dev-status-reread", tr("Last refresh failed", "Dernière relecture en échec"), e, retry(cx), cx));
                }
            }
        }

        let mut kernel_rows: Vec<AnyElement> = Vec::new();
        if self.kernels.missing {
            kernel_rows.push(pending(tr("Unavailable with this version of the harness.", "Non disponible avec cette version du harness."), cx));
        } else {
            match &self.kernels.value {
                None => kernel_rows.push(match &self.kernels.error {
                    Some(e) => failed("dev-kernels-retry", tr("Could not load kernels", "Noyaux illisibles"), e, retry(cx), cx),
                    None => pending(if connected { tr("Loading kernels…", "Lecture des noyaux…") } else { tr("No connection to the harness.", "Le harness n'est pas joint.") }, cx),
                }),
                Some(ids) if ids.is_empty() => kernel_rows.push(pending(tr(
                    "No Python processes are running.",
                    "Aucun processus Python ne tourne en ce moment.",
                ), cx)),
                Some(ids) => {
                    let store = self.store.read(cx);
                    let infos: Vec<_> = ids.iter().map(|id| (id.clone(), task_info(store, id))).collect();
                    for (i, (id, info)) in infos.into_iter().enumerate() {
                        let open_id = id.clone();
                        kernel_rows.push(
                            row()
                                .child(div().flex_none().size(px(6.0)).rounded_full().bg(t.git_added))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .child(
                                            div()
                                                .truncate()
                                                .text_role(typography::ROW_TITLE, cx)
                                                .text_color(t.fg)
                                                .child(info.title.clone())
                                                .when(info.side, |d| d.child(div().text_color(t.fg_muted).child(tr(" · side chat", " · chat latéral")))),
                                        )
                                        .child(
                                            div().truncate().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_faint).child(id),
                                        ),
                                )
                                .when(info.known, |d| {
                                    d.child(
                                        Button::new(SharedString::from(format!("dev-kernel-open-{i}")))
                                            .tone(Tone::Ghost)
                                            .label(tr("Open", "Ouvrir"))
                                            .title(tr_format!("Open {}", "Ouvrir {}", info.title))
                                            .on_click(move |_, _, cx| open_task(&open_id, cx)),
                                    )
                                })
                                .into_any_element(),
                        );
                    }
                }
            }
        }

        div()
            .child(section("agents-dev-status", tr("Session and settings hosts", "Hôtes des sessions et des réglages"), Some(div().child("harness_status").into_any_element()), true, group(status_rows, cx), cx))
            .child(section(
                "agents-dev-kernels",
                tr("Active Python kernels", "Noyaux Python actifs"),
                Some(div().child("harness_kernels").into_any_element()),
                false,
                group(kernel_rows, cx),
                cx,
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `sandbox` / `python` à `null` : « Inconnue » / « Aucun interpréteur » ; absents : rien.
    #[test]
    fn isolation_et_python_null() {
        let null: HarnessStatus = serde_json::from_value(serde_json::json!({"available": true, "version": "0.2.2", "sandbox": null, "python": null}))
            .expect("statut");
        assert_eq!(null.sandbox.as_deref(), Some(""));
        assert_eq!(null.python.as_deref(), Some(""));
        let absent: HarnessStatus = serde_json::from_value(serde_json::json!({"available": true, "version": "0.2.2"})).expect("statut");
        assert_eq!((absent.sandbox, absent.python), (None, None));
        let set: HarnessStatus = serde_json::from_value(serde_json::json!({"available": true, "version": "0.2.2", "python": "python3"})).expect("statut");
        assert_eq!(set.python.as_deref(), Some("python3"));
    }

    #[test]
    fn lecture_refus_garde_la_valeur() {
        let mut r: Read<Vec<String>> = Read::default();
        r.apply(Ok(vec!["a".into()]), Some("harness_kernels"));
        r.apply(Err("boom".into()), Some("harness_kernels"));
        assert_eq!(r.value.as_deref(), Some(&["a".to_string()][..]));
        assert_eq!(r.error.as_deref(), Some("boom"));
        assert!(!r.missing);
        r.apply(Err("méthode inconnue : harness_kernels".into()), Some("harness_kernels"));
        assert!(r.missing);
        r.apply(Ok(vec![]), Some("harness_kernels"));
        assert_eq!(r, Read { value: Some(vec![]), error: None, missing: false });
    }
}
