//! Page d'un moteur (`settings/EnginePage.tsx`) : ce que le harness en dit (`EngineDescriptor`),
//! son programme et ses comptes ([`EngineSetupSections`]), son catalogue (`harness_models`), ses
//! places (`harness_engine_places`, `harness_set_engine_limit` : la limite est par moteur et par
//! machine) ; un bouton le retient pour les nouvelles tâches. Un pilote d'API (le moteur
//! compatible OpenAI) n'a ni programme ni comptes : ses instances (Fournisseurs) les remplacent,
//! et son catalogue est celui d'une instance quand il n'en a pas d'implicite.

use inser_ui::control::{Control, ControlStyle as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use inser_agents::defaults::{Choice, TaskDefaultsStore, initial_choice, instances_of, needs_instance, PERMISSION_MODES, task_defaults_of};
use inser_agents::derive::ago;
use inser_agents::harness::{ApiEndpointId, EngineDescriptor, EnginePlaces, InstanceAvailability, ModelInfo};
use inser_agents::model_choice::{ModelChoice, effort_label, resolve_choice};
use inser_agents::settings::mcp::{clamp_limit, occupancy};
use inser_agents::settings::page_models::{ModelsBody, catalog_source};
use inser_agents::settings::pages::{NamedPage, OPENCODE, SettingsPage, accounts_label, engine_mode_name, engine_summary, isolation_label, mode_effect, model_count};
use inser_agents::settings::setup::{engine_status, version_label};
use inser_agents::store::{AgentsStore, catalog_key};
use inser_agents_ui::widgets::settings_ui::{
    Button, WithFocus, engine_tile, failed, focusable, group, pending, row, row_icon_button, section, tag,
};
use inser_agents_ui::widgets::status::mode_label;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::{Lucide, tooltip};
use inser_ui::typography::{self, Typography as _};

use super::engine_setup::{EngineSetupSections, engine_status_line, note};
use crate::controls::{NumberChanged, NumberField, segmented};
use crate::roles;

/// État d'une instance, en clair.
pub fn availability_label(a: &InstanceAvailability) -> &'static str {
    match a {
        InstanceAvailability::Ready => tr("Ready", "Prête"),
        InstanceAvailability::Disabled => tr("Disabled", "Désactivée"),
        InstanceAvailability::Unavailable(_) => tr("Unavailable", "Indisponible"),
    }
}

/// Note de la section « Modèles » : l'instance montrée et le nombre de modèles.
pub fn models_aside(instance_name: Option<&str>, models: Option<&[ModelInfo]>, error: bool) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(name) = instance_name {
        parts.push(tr_format!("instance “{name}”", "instance « {name} »"));
    }
    if let Some(m) = models.filter(|m| !m.is_empty() && !error) {
        parts.push(model_count(m.len()));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Fin de la ligne d'efforts d'un modèle : mode rapide et modes restreints (rien s'il les a tous).
pub fn model_tail(m: &ModelInfo) -> String {
    let mut s = String::new();
    if let Some(fast) = &m.fast {
        s.push_str(&tr_format!(" · Fast mode: {}", " · Mode rapide : {}", if fast.description.is_empty() { &fast.id } else { &fast.description }));
    }
    let modes: Vec<_> = PERMISSION_MODES.iter().filter(|mode| m.modes.contains(mode)).map(|mode| mode_label(*mode)).collect();
    if !modes.is_empty() && modes.len() < PERMISSION_MODES.len() {
        s.push_str(&tr_format!(" · Modes: {}", " · Modes : {}", modes.join(", ")));
    }
    s
}

pub struct EnginePage {
    pub engine: String,
    store: Entity<AgentsStore>,
    defaults: Entity<TaskDefaultsStore>,
    setup: Entity<EngineSetupSections>,
    limit_field: Option<Entity<NumberField>>,
    /// Limite affichée (pour ignorer l'écho du champ).
    shown_limit: Option<u32>,
    /// Catalogue déjà demandé (`catalog_key`).
    requested: Option<String>,
    /// OpenCode : sa configuration (identité, programme ou serveur, variables, modèles), sous
    /// ses réglages de moteur, si le harness l'offre.
    opencode: Option<Entity<super::opencode::OpenCodePage>>,
    _subscriptions: Vec<Subscription>,
}

impl EnginePage {
    pub fn new(engine: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let defaults = TaskDefaultsStore::global(cx);
        let setup = cx.new(|cx| EngineSetupSections::new(engine.clone(), window, cx));
        let subscriptions = vec![
            cx.observe(&store, |this, _, cx| {
                this.request_models(cx);
                cx.notify();
            }),
            cx.observe(&defaults, |_, _, cx| cx.notify()),
        ];
        let api = store.read(cx).settings_engines().iter().any(|e| e.id == engine && e.is_api());
        // Relue à chaque ouverture de la page : l'occupation change avec les tours.
        store.update(cx, |s, cx| {
            if api {
                s.load_providers(false, cx).detach();
            } else if s.harness_announces("harness_engine_maintenance") {
                s.load_setup(&engine, false, cx).detach();
            }
            s.load_places(true, cx).detach();
        });
        let opencode = (engine == OPENCODE && store.read(cx).settings_method_offered("harness_opencode_settings"))
            .then(|| cx.new(|cx| super::opencode::OpenCodePage::new(window, cx)));
        let mut this =
            Self { engine, store, defaults, setup, limit_field: None, shown_limit: None, requested: None, opencode, _subscriptions: subscriptions };
        this.request_models(cx);
        this
    }

    fn descriptor(&self, cx: &App) -> Option<EngineDescriptor> {
        self.store.read(cx).settings_engines().iter().find(|e| e.id == self.engine).cloned()
    }

    fn request_models(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.descriptor(cx) else { return };
        let Ok(instance) = catalog_source(self.store.read(cx), &e) else {
            self.requested = None;
            return;
        };
        let key = catalog_key(&e.id, instance.as_deref());
        if self.requested.as_ref() == Some(&key) {
            return;
        }
        let retry = self.store.read(cx).model_errors.contains_key(&key);
        self.requested = Some(key);
        self.store.update(cx, |s, cx| s.load_models(&e.id, retry, instance.as_deref(), cx)).detach();
    }

    fn set_limit(&self, limit: Option<u32>, cx: &mut App) {
        let engine = self.engine.clone();
        self.store.update(cx, |s, cx| s.set_engine_limit(&engine, limit, cx)).detach();
    }

    fn header(&self, e: &EngineDescriptor, used: bool, selectable: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let setup = s.setup.get(&e.id);
        let status = engine_status(e.into(), setup, s.providers.instances.as_deref());
        let version = version_label(setup.and_then(|x| x.program.as_ref()).and_then(|p| p.version.as_deref()));
        // Les comptes et les modèles ont leur section, plus bas.
        // Sous Bash, les sessions tournent dans son bac à sable, quoi qu'en dise le Kernel des réglages.
        let summary = if s.is_bash() {
            isolation_label(inser_agents::harness::Isolation::Bash).to_string()
        } else {
            engine_summary(e, None).into_iter().nth(1).unwrap_or_default()
        };
        let engine = e.id.clone();
        let defaults = self.defaults.clone();
        div()
            .mb(px(36.0))
            .flex()
            .items_center()
            .gap(px(14.0))
            .child(engine_tile(&e.id, true, cx))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .flex_wrap()
                            .items_baseline()
                            .gap_x(px(10.0))
                            .child(
                                div()
                                    .id("agents-engine-title")
                                    .role(gpui_kit::Role::Heading)
                                    .aria_label(e.name.clone())
                                    .text_role(typography::SETTINGS_TITLE, cx)
                                    .text_color(t.fg)
                                    .child(e.name.clone()),
                            )
                            .when_some(version, |d, v| d.child(div().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_soft).child(v)))
                            .when(!e.name.eq_ignore_ascii_case(&e.id), |d| {
                                d.child(div().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_faint).child(e.id.clone()))
                            })
                            .when(!e.name.eq_ignore_ascii_case(&e.provider_name) && !e.id.eq_ignore_ascii_case(&e.provider_name), |d| {
                                d.child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_faint).child(e.provider_name.clone()))
                            }),
                    )
                    .child(div().mt(px(4.0)).child(engine_status_line("engine-status", &status, format!(" · {summary}"), cx))),
            )
            .child(if !selectable {
                div().into_any_element()
            } else if used {
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_role(typography::LABEL, cx)
                    .text_color(t.fg_muted)
                    .child(Icon::new(Lucide::Check).with_size(px(13.0)))
                    .child(tr("Used for new sessions", "Utilisé pour les nouvelles sessions"))
                    .into_any_element()
            } else {
                Button::new("engine-use")
                    .label(tr("Use for new sessions", "Utiliser pour les nouvelles sessions"))
                    .on_click(move |_, _, cx| {
                        let choice = Choice { engine: Some(engine.clone()), model: None, effort: None };
                        defaults.update(cx, |d, cx| d.set_choice(choice, cx));
                    })
                    .into_any_element()
            })
            .into_any_element()
    }

    /// Les instances d'un pilote d'API : nom, adresse, état et sa raison. Elles se gèrent dans Fournisseurs.
    fn instances_section(&self, e: &EngineDescriptor, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let instances = s.providers.instances.clone();
        let error = s.providers.error.clone();
        let mut body: Vec<AnyElement> = match &instances {
            None => vec![match error {
                Some(err) => failed("instances-retry", tr("Could not load instances", "Instances illisibles"), &err, |_, _, cx| {
                    AgentsStore::global(cx).update(cx, |s, cx| s.load_providers(true, cx)).detach();
                }, cx),
                None => pending(tr("Loading instances…", "Lecture des instances…"), cx),
            }],
            Some(list) => {
                let own = instances_of(&e.id, Some(list));
                if own.is_empty() {
                    vec![pending(tr("No instances yet.", "Aucune instance pour l'instant."), cx)]
                } else {
                    own.into_iter()
                        .map(|v| {
                            row()
                                .items_start()
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .child(
                                            div()
                                                .flex()
                                                .min_w_0()
                                                .items_baseline()
                                                .gap(px(8.0))
                                                .child(div().truncate().text_color(t.fg).child(v.label.clone().unwrap_or(v.id.clone())))
                                                .when(v.label.as_ref().is_some_and(|l| *l != v.id), |d| {
                                                    d.child(div().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_faint).child(v.id.clone()))
                                                }),
                                        )
                                        .when_some(v.base_url.clone(), |d, url| {
                                            d.child(note(url, t.fg_muted, cx).truncate().text_role(roles::MONO_CAPTION, cx))
                                        })
                                        .when_some(
                                            match &v.availability {
                                                InstanceAvailability::Unavailable(r) => Some(r.clone()),
                                                _ => None,
                                            },
                                            |d, r| d.child(note(r, t.diag_warning, cx)),
                                        ),
                                )
                                .child(div().flex_none().text_color(t.fg_soft).child(availability_label(&v.availability)))
                                .into_any_element()
                        })
                        .collect()
                }
            }
        };
        body.push(
            row()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .text_role(typography::DESCRIPTION, cx)
                        .text_color(t.fg_muted)
                        .child(tr(
                            "Manage endpoints, replace keys, or disable or remove an instance.",
                            "Ajouter un point d'accès, remplacer une clé, désactiver ou retirer une instance :",
                        )),
                )
                .child(Button::new("open-providers").label(tr("Open Providers", "Ouvrir Fournisseurs")).on_click(|_, _, cx| {
                    AgentsStore::global(cx).update(cx, |s, cx| s.show_settings_page(SettingsPage::Named(NamedPage::Providers), cx));
                }))
                .into_any_element(),
        );
        section(
            "agents-engine-instances",
            "Instances",
            Some(div().child(tr(
                "one URL and one key per instance. No installation or account required",
                "ni programme à installer ni comptes : une adresse et une clé par instance",
            )).into_any_element()),
            true,
            group(body, cx),
            cx,
        )
        .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn models_section(
        &self,
        e: &EngineDescriptor,
        models: Option<&[ModelInfo]>,
        error: Option<String>,
        instance: Option<String>,
        instance_name: Option<String>,
        waiting: Option<&ModelsBody>,
        default_model: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.tokens();
        let account_waits = !e.accounts && matches!(waiting, Some(ModelsBody::NoProgram));
        let body: Vec<AnyElement> = if account_waits {
            vec![pending(tr(
                "Account and models will load when a compatible version is detected.",
                "Le compte et les modèles seront lus dès qu’une version compatible sera détectée.",
            ), cx)]
        } else if let Some(w) = waiting.and_then(ModelsBody::text) {
            vec![pending(w, cx)]
        } else if models.is_none() {
            vec![pending(tr("Loading catalog…", "Chargement du catalogue…"), cx)]
        } else if let Some(err) = &error {
            let engine = e.id.clone();
            vec![
                row()
                    .child(
                        div()
                            .id("models-error")
                            .role(gpui_kit::Role::Label)
                            .aria_label(tr_format!("Catalog unavailable: {err}", "Catalogue indisponible : {err}"))
                            .min_w_0()
                            .flex_1()
                            .text_color(t.diag_error)
                            .child(tr_format!("Catalog unavailable: {err}", "Catalogue indisponible : {err}")),
                    )
                    .child(Button::new("models-retry").label(tr("Retry", "Réessayer")).on_click(move |_, _, cx| {
                        let engine = engine.clone();
                        let instance = instance.clone();
                        AgentsStore::global(cx).update(cx, |s, cx| s.load_models(&engine, true, instance.as_deref(), cx)).detach();
                    }))
                    .into_any_element(),
            ]
        } else if models.is_some_and(|m| m.is_empty()) {
            vec![pending(tr("The engine lists no models.", "Aucun modèle déclaré par le moteur."), cx)]
        } else {
            models.unwrap_or_default().iter().map(|m| model_row(m, default_model.as_deref() == Some(m.id.as_str()), cx)).collect()
        };
        let aside = if waiting.is_some() { None } else { models_aside(instance_name.as_deref(), models, error.is_some()) };
        let title = if account_waits { tr("Account and models", "Compte et modèles") } else { tr("Models", "Modèles") };
        section("agents-engine-models", title, aside.map(|a| div().child(a).into_any_element()), false, group(body, cx), cx).into_any_element()
    }

    fn places_rows(&mut self, e: &EngineDescriptor, limitable: bool, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let slot = s.places.clone();
        let titles = s.titles();
        let Some(view) = slot.view.clone() else {
            return vec![match slot.error {
                Some(err) => failed("places-retry", tr("Could not load slots", "Places illisibles"), &err, |_, _, cx| {
                    AgentsStore::global(cx).update(cx, |s, cx| s.load_places(true, cx)).detach();
                }, cx),
                None => pending(tr("Loading slots…", "Lecture des places…"), cx),
            }];
        };
        let places = view
            .engines
            .iter()
            .find(|p| p.engine == e.id)
            .cloned()
            .unwrap_or(EnginePlaces { engine: e.id.clone(), limit: None, running: vec![], queued: vec![] });
        let limit = match slot.saving.get(&e.id) {
            Some(saving) => *saving,
            None => places.limit,
        };
        let refused = slot.action_errors.get(&e.id).cloned();
        let name = |task: &str| titles.get(task).cloned().unwrap_or_else(|| task.to_string());
        let now = inser_agents::now_ms();
        let mut rows: Vec<AnyElement> = Vec::new();

        if let Some(err) = &view.error {
            rows.push(
                row()
                    .id("places-error")
                    .role(gpui_kit::Role::Label)
                    .aria_label(err.clone())
                    .text_role(typography::DESCRIPTION, cx)
                    .text_color(t.diag_error)
                    .child(err.clone())
                    .into_any_element(),
            );
        }

        if !limitable {
            rows.push(
                row()
                    .child(
                        div().min_w_0().flex_1().child(div().text_color(t.fg).child(tr("Concurrent turns", "Tours simultanés"))).child(note(
                            tr(
                                "Unlimited. The harness manages slots only for registered engines. This driver is not registered.",
                                "Sans limite : le harness ne règle les places que des moteurs de son registre, pas celles de ce pilote.",
                            ),
                            t.fg_muted,
                            cx,
                        )),
                    )
                    .into_any_element(),
            );
        } else {
            // Le champ suit la limite (enregistrée ou en cours d'enregistrement) et les bornes du harness.
            self.shown_limit = limit;
            let field = limit.map(|l| {
                let field = match &self.limit_field {
                    Some(f) => f.clone(),
                    None => {
                        let f = cx.new(|cx| NumberField::new(l as f64, view.min_limit as f64, view.max_limit as f64, 1.0, None, window, cx));
                        self._subscriptions.push(cx.subscribe(&f, |this, _, ev: &NumberChanged, cx| {
                            let n = ev.0;
                            if n.fract() == 0.0 && n >= 0.0 && Some(n as u32) != this.shown_limit {
                                this.set_limit(Some(n as u32), cx);
                            }
                        }));
                        self.limit_field = Some(f.clone());
                        f
                    }
                };
                let (min, max) = (view.min_limit as f64, view.max_limit as f64);
                field.update(cx, |f, cx| {
                    f.set_bounds(min, max, cx);
                    f.set_value(l as f64, window, cx);
                });
                field
            });
            let running = places.running.len();
            let (min, max) = (view.min_limit, view.max_limit);
            let this = cx.entity().downgrade();
            rows.push(
                row()
                    .py(px(12.0))
                    .child(
                        div().min_w_0().flex_1().child(div().text_color(t.fg).child(tr("Concurrent turns", "Tours simultanés"))).child(note(
                            tr(
                                "Extra turns wait in the queue. Lowering the limit never stops a running turn. Unlimited by default.",
                                "Au-delà, un tour attend en file ; un tour en cours n'est jamais arrêté par une limite plus basse. Sans limite par défaut.",
                            ),
                            t.fg_muted,
                            cx,
                        )),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(segmented(
                                format!("agents-engine-limit-{}", e.id),
                                &limit.is_some(),
                                vec![(false, tr("Unlimited", "Sans limite").into()), (true, tr("Limit", "Limiter").into())],
                                move |limited, _, cx| {
                                    let next = limited.then(|| clamp_limit(running.max(2) as f64, min, max));
                                    let _ = this.update(cx, |this, cx| this.set_limit(next, cx));
                                },
                                cx,
                            ))
                            .children(field),
                    )
                    .into_any_element(),
            );
        }

        if let Some(refused) = refused {
            let engine = e.id.clone();
            rows.push(
                row()
                    .min_h(px(40.0))
                    .py(px(6.0))
                    .child(
                        div()
                            .id("places-refused")
                            .role(gpui_kit::Role::Label)
                            .aria_label(refused.clone())
                            .min_w_0()
                            .flex_1()
                            .text_role(typography::DESCRIPTION, cx)
                            .text_color(t.diag_error)
                            .child(refused),
                    )
                    .child(row_icon_button("places-dismiss", Lucide::X, tr("Dismiss", "Masquer"), false, move |_, _, cx| {
                        AgentsStore::global(cx).update(cx, |s, cx| s.dismiss_places_error(&engine, cx));
                    }, cx))
                    .into_any_element(),
            );
        }

        let running_names: Vec<String> = places.running.iter().map(|r| name(r)).collect();
        let queued_names: Vec<String> = places.queued.iter().map(|q| name(&q.task)).collect();
        let queued_text: Vec<String> = places.queued.iter().map(|q| format!("{} ({})", name(&q.task), ago(Some(q.since_ms), now))).collect();
        let shown = EnginePlaces { limit, ..places.clone() };
        rows.push(
            row()
                .items_start()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(div().text_color(t.fg).child(tr("Slot usage", "Occupation")))
                        .when(!running_names.is_empty(), |d| {
                            let tip: SharedString = running_names.join("\n").into();
                            d.child(
                                div()
                                    .id("places-running")
                                    .child(note(tr_format!("In progress: {}", "En cours : {}", running_names.join(", ")), t.fg_muted, cx).truncate())
                                    .tooltip(move |w, cx| tooltip(tip.clone(), w, cx)),
                            )
                        })
                        .when(!queued_names.is_empty(), |d| {
                            let tip: SharedString = queued_names.join("\n").into();
                            d.child(
                                div()
                                    .id("places-queued")
                                    .child(note(tr_format!("Queued: {}", "En file : {}", queued_text.join(", ")), t.diag_warning, cx).truncate())
                                    .tooltip(move |w, cx| tooltip(tip.clone(), w, cx)),
                            )
                        }),
                )
                .child(div().flex_none().text_color(t.fg_soft).child(occupancy(&shown)))
                .into_any_element(),
        );
        rows
    }
}

fn model_row(m: &ModelInfo, is_default: bool, cx: &App) -> AnyElement {
    let t = cx.tokens();
    let efforts: AnyElement = if m.efforts.is_empty() {
        div().child(tr("No effort setting", "Sans réglage d'effort")).into_any_element()
    } else {
        let mut line = div().flex().flex_wrap().child(tr("Effort:\u{a0}", "Effort :\u{a0}"));
        for (i, effort) in m.efforts.iter().enumerate() {
            let default = m.default_effort.as_ref() == Some(effort);
            if i > 0 {
                line = line.child("\u{a0}·\u{a0}");
            }
            line = line.child(div().when(default, |d| d.text_color(t.fg_soft)).child(effort_label(effort)));
            if default {
                line = line.child(tr("\u{a0}(default)", "\u{a0}(par défaut)"));
            }
        }
        line.into_any_element()
    };
    let tail = model_tail(m);
    row()
        .items_start()
        .child(
            div()
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .flex_wrap()
                        .items_baseline()
                        .gap_x(px(8.0))
                        .gap_y(px(4.0))
                        .child(div().text_color(t.fg).child(m.name.clone()))
                        .when(m.name != m.id, |d| d.child(div().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_faint).child(m.id.clone())))
                        .when(is_default, |d| d.child(tag(tr("default for new sessions", "par défaut des nouvelles sessions"), cx))),
                )
                .when(!m.description.is_empty(), |d| d.child(note(m.description.clone(), t.fg_muted, cx)))
                .child(
                    div()
                        .mt(px(2.0))
                        .flex()
                        .flex_wrap()
                        .text_role(typography::DESCRIPTION, cx)
                        .text_color(t.fg_faint)
                        .child(efforts)
                        .when(!tail.is_empty(), |d| d.child(tail)),
                ),
        )
        .into_any_element()
}

impl Render for EnginePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let Some(e) = self.descriptor(cx) else { return div() };
        let s = self.store.read(cx);
        let instances = s.providers.instances.clone();
        let source = catalog_source(s, &e);
        let selectable = source.is_ok();
        let waiting = source.as_ref().err();
        let catalog_instance = source.as_ref().ok().cloned().flatten();
        let key = catalog_key(&e.id, catalog_instance.as_deref());
        let models: Option<Vec<ModelInfo>> =
            if selectable { s.models.get(&key).cloned() } else { None };
        let model_error = s.model_errors.get(&key).cloned();
        let engines = s.engines.clone();
        let d = task_defaults_of(&self.defaults.read(cx).defaults);
        let start = initial_choice(&Choice { engine: d.engine.clone(), model: d.model.clone(), effort: d.effort.clone() }, &engines);
        let used = start.0 == e.id;
        let default_model = used
            .then(|| resolve_choice(models.as_deref().unwrap_or_default(), &ModelChoice { model: start.1.clone(), effort: start.2.clone() }).model)
            .flatten();
        let instance_name = catalog_instance.as_ref().map(|id| {
            instances_of(&e.id, instances.as_deref()).into_iter().find(|v| &v.id == id).and_then(|v| v.label.clone()).unwrap_or(id.clone())
        });

        let back = WithFocus::new("engine-back", move |focus, _, cx| {
            let t = *cx.tokens();
            focusable(div().id("engine-back"), &focus, true, cx)
            .role(gpui_kit::Role::Button)
            .aria_label("Agents")
            .aria_description(tr("Back to list (Esc)", "Retour à la liste (Échap)"))
            .mt(px(-12.0))
            .mb(px(18.0))
            .ml(px(-8.0))
            .flex()
            .control(Control::LG, (28.0, 6.0), cx)
            .items_center()
            .gap(px(6.0))
            .pr(px(10.0))
            .pl(px(8.0))
            .text_role(typography::LABEL, cx)
            .text_color(t.fg_soft)
            .cursor_pointer()
            .hover(move |s| s.bg(t.panel_hover).text_color(t.fg))
            .tooltip(|w, cx| tooltip(tr("Back to list (Esc)", "Retour à la liste (Échap)"), w, cx))
            .on_click(|_, _, cx| {
                AgentsStore::global(cx).update(cx, |s, cx| s.show_settings_page(SettingsPage::Named(NamedPage::Engines), cx));
            })
            .child(div().text_color(t.fg_muted).child(Icon::new(Lucide::ArrowLeft).with_size(px(14.0))))
            .child("Agents")
            .into_any_element()
        });

        // Un moteur que le harness des sessions ne propose pas (OpenRouter sous Bash) ne se choisit pas.
        let choosable = selectable && engines.iter().any(|x| x.id == e.id);
        let header = self.header(&e, used, choosable, cx);
        let setup_part: AnyElement = if e.is_api() { self.instances_section(&e, cx) } else { self.setup.clone().into_any_element() };
        let models_part = self.models_section(&e, models.as_deref(), model_error, catalog_instance.clone(), instance_name, waiting, default_model, cx);

        let own_names = PERMISSION_MODES.iter().any(|m| engine_mode_name(&e, *m, mode_label(*m)).is_some());
        let modes = PERMISSION_MODES
            .iter()
            .map(|m| {
                let own = engine_mode_name(&e, *m, mode_label(*m));
                row()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .flex()
                                    .min_w_0()
                                    .items_baseline()
                                    .gap(px(8.0))
                                    .child(div().text_color(t.fg).child(mode_label(*m)))
                                    .when_some(own, |d, own| {
                                        d.child(div().truncate().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(tr_format!(
                                            "“{own}”",
                                            "« {own} »")))
                                    }),
                            )
                            .child(note(mode_effect(*m), t.fg_muted, cx)),
                    )
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let modes_section = section(
            "agents-engine-modes",
            tr("Permission modes", "Modes de permission"),
            own_names.then(|| div().child(tr("the engine’s name for each mode is in quotes", "entre guillemets : le nom chez le moteur")).into_any_element()),
            false,
            group(modes, cx),
            cx,
        );

        let keys_section = (!e.api_endpoints.is_empty()).then(|| {
            let rows = e
                .api_endpoints
                .iter()
                .map(|a| {
                    // Chez Claude Code, OpenRouter n'est pas un autre moteur : sans le dire, la ligne surprend.
                    let gateway = e.id == "claude" && a.id == ApiEndpointId::Openrouter;
                    row()
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(div().text_color(t.fg).child(a.name.clone()))
                                .when(gateway, |d| d.child(note(tr("Gateway to Claude models.", "Passerelle vers les modèles Claude."), t.fg_muted, cx))),
                        )
                        .child(div().truncate().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_muted).child(a.variable.clone()))
                        .into_any_element()
                })
                .collect::<Vec<_>>();
            section(
                "agents-engine-keys",
                tr("Accepted API keys", "Clés d'API acceptées"),
                Some(div().child(tr(
                    "one per instance, stored in the machine’s vault. See Providers",
                    "une par instance, au coffre de la machine : voir Fournisseurs",
                )).into_any_element()),
                false,
                group(rows, cx),
                cx,
            )
        });

        let mut run = self.places_rows(&e, needs_instance(Some(&e), instances.as_deref()) != Some(true), window, cx);
        run.push(
            row()
                .child(div().min_w_0().flex_1().text_color(t.fg).child(tr("Isolation", "Isolation")))
                .child(div().text_color(t.fg_soft).child(isolation_label(e.isolation)))
                .into_any_element(),
        );
        run.push(
            row()
                .child(div().min_w_0().flex_1().text_color(t.fg).child(tr("Accounts", "Comptes")))
                .child(div().text_color(t.fg_soft).child(accounts_label(&e)))
                .into_any_element(),
        );
        let run_section = section(
            "agents-engine-run",
            tr("Execution", "Exécution"),
            Some(div().child(tr("limit and queue on this machine", "limite et file de cette machine")).into_any_element()),
            false,
            group(run, cx),
            cx,
        );

        div()
            .text_role(typography::BODY, cx)
            .child(back)
            .child(header)
            .child(setup_part)
            .child(models_part)
            .child(modes_section)
            .children(keys_section)
            .child(run_section)
            .children(self.opencode.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::{FastTier, PermissionMode};

    #[gpui_kit::test]
    fn grok_montre_son_code_et_pas_de_programme(cx: &mut gpui_kit::TestAppContext) {
        use crate::test_support::{engine, fresh};
        use gpui_kit::{Bounds, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
        use inser_agents::store::{EngineOp, EngineSetup, HarnessLink};

        let store = fresh(cx);
        store.update(cx, |s, _| {
            s.link = HarnessLink::Ready;
            s.rpc_protocol = Some(4);
            s.harness_methods = Some(Default::default());
            let mut grok = engine("grok", "Grok", "Grok");
            grok.accounts = true;
            grok.login_methods = vec!["device".into()];
            s.engines = vec![grok];
            let view = |connected: bool| serde_json::from_value(serde_json::json!({
                "provider": "grok", "connected": connected, "live": false, "runtime": { "state": "ready", "expected": "" }
            })).unwrap();
            s.setup.insert("grok".into(), EngineSetup {
                no_program: true,
                accounts: Some(serde_json::from_value(serde_json::json!([{ "id": "cli", "borrowed": true }, { "id": "default" }])).unwrap()),
                views: [("cli".to_string(), view(true)), ("default".to_string(), view(false))].into(),
                ..Default::default()
            });
        });
        let (window, _) = cx.update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(960.0), px(900.0)) })),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| EnginePage::new("grok".into(), w, cx))).unwrap()
        });
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("engine-status").label().unwrap().starts_with("CLI sign-in"));
            assert!(w.try_find("program-retry").is_none());
            assert!(w.try_find("program-refresh").is_none());
            // Le login du CLI sert le compte principal : une seule ligne, et un autre compte s'ajoute.
            assert!(w.try_find("acct-default-sign-in").is_none());
            assert!(w.try_find("login-device-code").is_none());
        }).unwrap();
        store.update(cx, |s, cx| {
            s.setup.get_mut("grok").unwrap().op = Some(EngineOp::Login {
                account: "default".into(),
                url: Some("https://accounts.x.ai/oauth2/device".into()),
                code: Some("ABCD-1234".into()),
            });
            cx.notify();
        });
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("login-open").label(), Some("Open page"));
            assert!(w.try_find("login-cancel").is_some());
        }).unwrap();
    }

    #[gpui_kit::test]
    fn opencode_rpc4_attend_un_programme_retenu_avant_de_lire_le_catalogue(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{Bounds, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
        use inser_agents::harness::{CompatibilityStatus, ProgramSource, ProgramView, harness_client};
        use inser_agents::settings::page_models::{models_body, models_request};
        use inser_agents::store::HarnessLink;
        use crate::test_support::{engine, fresh};

        let store = fresh(cx);
        let mock = cx.update(harness_client).mock().cloned().unwrap();
        mock.patch_program(OPENCODE, |p| {
            p.compatibility.message = Some("Diagnostic du moteur".into());
            p.compatibility.recommended_version = Some("2.5.1".into());
            p.machine = Some(ProgramView {
                path: "/exemple/opencode".into(), version: Some("2.4.5".into()), compatibility: p.compatibility.clone(),
            });
        });
        store.update(cx, |s, _| {
            s.link = HarnessLink::Ready;
            s.rpc_protocol = Some(4);
            s.harness_methods = Some(["harness_engine_maintenance".to_string(), "harness_models".to_string()].into());
            s.engines = vec![engine("codex", "Codex", "ChatGPT"), engine(OPENCODE, "OpenCode", "OpenCode")];
            // Une erreur en cache, antérieure à la lecture du diagnostic.
            s.model_errors.insert(OPENCODE.into(), "Ancien refus".into());
            s.models.insert(OPENCODE.into(), Vec::new());
        });
        let (window, _) = cx.update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(960.0), px(900.0)) })),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| EnginePage::new(OPENCODE.into(), w, cx))).unwrap()
        });
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("engine-status").label().unwrap().starts_with("Unverified version"));
            assert!(w.find("machine-compatibility").label().unwrap().contains("2.5.1"));
            assert!(w.try_find("program-compatibility").is_none());
            assert!(w.try_find("engine-use").is_none());
            assert!(w.try_find("models-retry").is_none());
            assert!(w.try_find("program-install").is_none(), "la maintenance seule ne permet pas l’installation");
            let s = store.read(cx);
            assert_eq!(models_body(s, &s.engines[1]), ModelsBody::NoProgram);
            assert_eq!(models_request(s, &s.engines[1]), (false, None));
        }).unwrap();
        store.update(cx, |s, cx| {
            s.harness_methods.as_mut().unwrap().insert("harness_engine_install".into());
            cx.notify();
        });
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("program-install").label(), Some("Install"));
        }).unwrap();
        assert!(mock.calls_to("harness_models").is_empty());
        assert!(mock.calls_to("harness_account").is_empty());
        mock.patch_program(OPENCODE, |p| {
            p.source = ProgramSource::Machine;
            p.path = Some("/exemple/opencode".into());
            p.version = Some("2.5.1".into());
            p.compatibility.status = CompatibilityStatus::Supported;
            p.compatibility.message = None;
        });
        store.update(cx, |s, cx| s.refresh_program(OPENCODE, cx)).detach();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("engine-use").is_some());
            assert!(w.try_find("program-install").is_none());
            assert!(!store.read(cx).model_errors.contains_key(OPENCODE));
        }).unwrap();
        assert_eq!(mock.calls_to("harness_models").len(), 1);
        assert!(mock.calls_to("harness_engine_install").is_empty());
        assert!(mock.calls_to("harness_engine_update").is_empty());
    }

    fn model(fast: bool, modes: Vec<PermissionMode>) -> ModelInfo {
        ModelInfo {
            id: "m".into(),
            resolved_id: None,
            name: "M".into(),
            description: String::new(),
            context_window: None,
            efforts: vec![],
            default_effort: None,
            fast: fast.then(|| FastTier { id: "fast".into(), description: String::new() }),
            modes,
        }
    }

    #[test]
    fn note_des_modeles() {
        assert_eq!(models_aside(None, None, false), None);
        let ms = vec![model(false, vec![]), model(false, vec![])];
        assert_eq!(models_aside(Some("Perso"), Some(&ms), false).as_deref(), Some("instance “Perso” · 2 models"));
        assert_eq!(models_aside(None, Some(&ms), true), None);
    }

    #[test]
    fn fin_de_ligne_d_un_modele() {
        assert_eq!(model_tail(&model(false, vec![])), "");
        assert_eq!(model_tail(&model(true, vec![])), " · Fast mode: fast");
        assert_eq!(model_tail(&model(false, PermissionMode::ALL.to_vec())), "");
        assert_eq!(model_tail(&model(false, PERMISSION_MODES.to_vec())), "");
        let restricted = model_tail(&model(false, vec![PermissionMode::Ask, PermissionMode::Auto]));
        assert!(restricted.contains("Auto") && !restricted.contains("Ask"));
        let restricted = model_tail(&model(false, vec![PermissionMode::Plan]));
        assert!(restricted.starts_with(" · Modes: "), "{restricted}");
    }

    #[test]
    fn etat_d_une_instance() {
        assert_eq!(availability_label(&InstanceAvailability::Ready), "Ready");
        assert_eq!(availability_label(&InstanceAvailability::Unavailable("x".into())), "Unavailable");
    }
}
