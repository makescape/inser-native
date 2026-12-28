//! Onglet « Mission » de la colonne de droite (`review/MissionTab.tsx`, lot C, AC-3.3 et AC-3.4 ;
//! Codescape `work_inspector`, `worker_detail`, `assembly_controls`) : l'appel de mission montré
//! (le dernier de la session sans choix), relu dans le journal du coordinateur toutes les 2 s tant
//! que l'onglet est affiché. Ses tâches et leur état ; une tâche ouvre sa fiche (dépendances,
//! consigne, raison, checkpoint accepté, session du travailleur et ses 6 derniers textes). Un plan
//! automatique dont chaque tâche est acceptée se prévisualise puis s'assemble, après confirmation,
//! dans le worktree de la session, si l'inventaire du harness annonce l'assemblage (AC-5.1) ;
//! un plan qui ne l'est pas le dit, sans renvoyer à un réglage.
//! Logique : `inser_agents::thread::mission`, store `inser_agents::review::missions::Missions`.

use inser_ui::control::{Control, ControlStyle as _};
use std::collections::HashSet;
use std::time::Duration;

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString,
    ScrollAnchor, ScrollHandle, StatefulInteractiveElement, Styled, Subscription, Task, Window, div, px,
};
use inser_agents::harness::{DiffKind, FileChange, PlanAction, PlanControlState, PlanHold, Role};
use inser_agents::review::missions::{AlertRoute, AssemblyStep, MissionSlot, Missions, candidate_of, mission_scope};
use inser_agents::review::open::open_mission;
use inser_agents::review::tabs::{NO_SESSION, ReviewTabs, active_tab};
use inser_agents::store::{AgentsStore, View};
use inser_agents::thread::agents::{bounded, strip_ansi};
use inser_agents::thread::mission::{
    MissionCall, MissionNode, MissionView, WorkerSession, assembly_ready, mission_calls, node_label, short_id, worker_messages,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::appearance::FONT_MONO;
use inser_ui::primitives::{Lucide, focus_ring};
use inser_ui::typography::{self, size};
use inser_ui::TokensExt;
use inser_ui::mode::AppMode;

use super::ui::{outline_button, solid_button};
use crate::theme::{ThreadTheme, ThreadTypography as _};
use crate::widgets::{ChatMarkdown, Variant};
use crate::widgets::settings_ui::{FieldSelect, SelectOption};

/// US28 · T144 : départs du plan, droits absents et arrêt avec accord distinct.
mod departures;
/// La mission pilotée par l'opérateur (DEV-INS-8), lue dans l'instantané du harness.
mod board;

/// US33 · T166 : assemblage vérifié (double d'hôte) ou mode manuel explicite (hôtes réels).
mod assembly;

/// Relecture du journal tant que l'onglet est affiché (Codescape : 2 s).
pub const MISSION_POLL_MS: u64 = 2000;

/// Fichiers du candidat montrés au plus (Codescape : 12).
pub const SHOWN_FILES: usize = 12;

/// Le journal des travailleurs reste lisible sur les versions qui ont retiré l'assemblage.
/// L'assemblage ne se propose que si l'inventaire du harness l'annonce (AC-5.1).
fn assembly_offered(store: &AgentsStore) -> bool {
    store.harness_announces("harness_plan_assembly")
}

/// Un plan manuel ne s'assemble pas ; aucun réglage ne le rend automatique après coup.
fn manual_plan_text() -> &'static str {
    tr(
        "This plan is manual. Only automatic plans support assembly.",
        "Ce plan est manuel : seul un plan automatique peut être assemblé.",
    )
}

fn empty_message(store: &AgentsStore, id: &str) -> String {
    if id == NO_SESSION || !store.tasks.contains_key(id) {
        return tr("Open a session to see its missions.", "Ouvre une session pour consulter ses missions.").into();
    }
    if !store.session_connected(id) {
        return tr("Reconnect the harness to see this session’s missions.", "Reconnecte le harness pour consulter les missions de cette session.").into();
    }
    let task = &store.tasks[id];
    if store.coordinator_in(id).is_some() {
        return tr("Open the coordinator’s session to see this worker’s mission.", "La mission de ce travailleur se consulte dans la session du coordinateur.").into();
    }
    if store.worker_session(id) {
        return tr(
            "The coordinator is no longer listed. You can continue working in this worker’s own session.",
            "Le coordinateur n’est plus dans la liste. Tu peux continuer dans la session de ce travailleur.",
        ).into();
    }
    if let Some(meta) = store.meta.get(id)
        && let (Some(placement), Some(mode)) = (meta.placement, meta.mode)
        && let Some(reason) = store.worker_start_issue(&task.engine, placement, Some(mode))
    {
        return tr_format!("No missions in this session. {reason}", "Aucune mission dans cette session. {reason}");
    }
    tr(
        "No missions in this session. Plans and workers started by the agent will appear here.",
        "Aucune mission dans cette session. Les plans et les travailleurs lancés par l’agent apparaissent ici.",
    ).into()
}

/// Une pause agit sur toutes les admissions du coordinateur. Un plan retiré ne repart
/// jamais, et un plan achevé n'a plus de lancement à suspendre.
fn plan_action(view: &MissionView, state: &PlanControlState) -> Option<PlanAction> {
    let plan = view.plan.as_deref()?;
    if state.holds.iter().any(|h| h.plan == plan && h.state == "retired")
        || view.nodes.iter().all(|n| matches!(n.state.as_str(), "done" | "failed" | "interrupted"))
    {
        return None;
    }
    Some(if state.paused { PlanAction::Resume } else { PlanAction::Pause })
}

fn hold_message(hold: &PlanHold) -> String {
    let reason = bounded(&strip_ansi(&hold.reason), 600).0;
    match hold.state.as_str() {
        "uncertain" => tr(
            "Launch unconfirmed. Check the worker session before continuing.",
            "Lancement non confirmé. Vérifie la session du travailleur avant de poursuivre.",
        ).into(),
        "retired" => tr("This plan was retired. Ask for a new plan for the remaining steps.", "Ce plan a été retiré. Demande un nouveau plan pour les étapes restantes.").into(),
        "conflict" => tr_format!(
            "Resolve the conflict in the retained worktrees before requesting a new plan. {reason}",
            "Conflit à résoudre dans les worktrees conservés avant de demander un nouveau plan. {reason}"
        ),
        "held" => tr_format!("{reason} Clear the hold before resuming the plan.", "{reason} Lève le blocage avant de reprendre le plan."),
        _ => format!("{reason} {}", bounded(&strip_ansi(&hold.action), 400).0),
    }
}

/// Le libellé d'une action en cours de l'assemblage.
pub fn acting_label(step: AssemblyStep) -> &'static str {
    match step {
        AssemblyStep::Propose => tr("Preparing candidate…", "Préparation du candidat…"),
        AssemblyStep::Materialize => tr("Writing to worktree…", "Écriture dans le worktree…"),
        AssemblyStep::Recover => tr("Rechecking status…", "Relecture de l'état…"),
    }
}

/// Le libellé d'un appel dans le choix des missions.
pub fn call_option(call: &MissionCall) -> String {
    match call.turn {
        Some(turn) => tr_format!("{} · turn {turn}", "{} · tour {turn}", call.title),
        None => call.title.clone(),
    }
}

/// Le texte de la confirmation d'assemblage.
pub fn assembly_text(plan: &str, candidate: &str, files: usize) -> String {
    let n = if files == 1 { tr("1 file", "1 fichier").to_string() } else { tr_format!("{files} files", "{files} fichiers") };
    tr_format!(
        "The harness writes the accepted changes from plan {plan} (candidate {}) to this session’s worktree, then creates a checkpoint. This affects {n}. Use “Restore” in Changes to undo. The project stays untouched until you select “Apply to project”. Protected paths require approval.",
        "Le harness écrit dans le worktree de cette session les changements acceptés du plan {plan} (candidat {}) : {n}, puis prend un checkpoint. « Restaurer » de l'onglet Changements revient en arrière. Le projet reste intact jusqu’à « Appliquer au projet ». Un chemin protégé demande une autorisation.",
        short_id(candidate)
    )
}

/// Le dernier appel seulement si aucun n'est demandé. Sans tour, un identifiant
/// ne peut servir que si le fil ne le réutilise pas.
pub fn chosen_call<'a>(calls: &'a [MissionCall], call: Option<&str>) -> Option<&'a MissionCall> {
    let Some(id) = call else { return calls.last() };
    let mut matched = calls.iter().filter(|c| c.call_id == id);
    let only = matched.next()?;
    matched.next().is_none().then_some(only)
}

pub struct MissionTab {
    task_id: SharedString,
    call: Option<String>,
    turn: Option<i64>,
    store: Entity<AgentsStore>,
    missions: Entity<Missions>,
    /// La vue peut rester en cache après un changement d'onglet ou de fenêtre.
    rendered: FocusHandle,
    /// L'appel relu (id, tour) et sa relecture périodique.
    polling: Option<(String, Option<i64>)>,
    /// Le dernier appel montré (sa confirmation survit à un aller-retour d'onglet).
    last: Option<(String, Option<i64>)>,
    _poll: Option<Task<()>>,
    confirming: bool,
    /// La confirmation d'annulation de la mission pilotée est ouverte (AC-5.6).
    confirm_cancel: bool,
    /// L'accord avant l'arrêt de la mission pilotée est ouvert (AC-5.6).
    confirm_stop: bool,
    /// La réponse saisie à la question d'un nœud (AC-5.7), créée à la première question.
    answer_input: Option<Entity<gpui_kit::component::input::InputState>>,
    /// « Annuler » de la confirmation : le focus y entre à l'ouverture (Échap ferme).
    cancel: FocusHandle,
    /// Fichiers du candidat dépliés.
    open_files: HashSet<String>,
    scroll: ScrollHandle,
    sheet: ScrollAnchor,
    sheet_shown: Option<(String, bool)>,
    /// L'arrêt en attente d'accord : la portée vue à l'ouverture (US28).
    stop_focus: FocusHandle,
    stop_confirm: Option<inser_agents::review::missions::StopScope>,
    /// US33 : les déroulés d'assemblage (aucun hôte capable hors double).
    assemblies: Entity<inser_agents::review::missions::assembly::Assemblies>,
    _subs: Vec<Subscription>,
}

impl MissionTab {
    /// `call` : l'appel de mission montré (son id), sinon le dernier de la session.
    pub fn new(task_id: impl Into<SharedString>, call: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_at(task_id, call, None, window, cx)
    }

    pub fn new_at(task_id: impl Into<SharedString>, call: Option<String>, turn: Option<i64>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let task_id: SharedString = task_id.into();
        let store = AgentsStore::global(cx);
        let missions = Missions::global(cx);
        let id = task_id.to_string();
        store.update(cx, |s, cx| s.load_transcript(&id, false, cx)).detach();
        let tabs = ReviewTabs::global(cx);
        let assemblies = inser_agents::review::missions::assembly::Assemblies::global(cx);
        let subs = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&missions, |_, _, cx| cx.notify()),
            cx.observe(&assemblies, |_, _, cx| cx.notify()),
            cx.observe(&tabs, |_, _, cx| cx.notify()),
            cx.observe_global::<AppMode>(|_, cx| cx.notify()),
            cx.observe_window_visibility(window, |_, _, _, cx| cx.notify()),
        ];
        let scroll = ScrollHandle::new();
        let sheet = ScrollAnchor::for_handle(scroll.clone());
        Self {
            task_id, call, turn, store, missions, rendered: cx.focus_handle(), polling: None, last: None, _poll: None, confirming: false, confirm_cancel: false, confirm_stop: false, answer_input: None,
            cancel: cx.focus_handle(), open_files: HashSet::new(), scroll, sheet, sheet_shown: None, stop_confirm: None, stop_focus: cx.focus_handle(),
            assemblies, _subs: subs,
        }
    }

    /// Montre l'appel `call` (sinon le dernier).
    pub fn set_call(&mut self, call: Option<String>, cx: &mut Context<Self>) {
        self.set_call_at(call, None, cx);
    }

    pub fn set_call_at(&mut self, call: Option<String>, turn: Option<i64>, cx: &mut Context<Self>) {
        if self.call != call || self.turn != turn {
            self.call = call;
            self.turn = turn;
            self.polling = None;
            self._poll = None;
            self.confirming = false;
            self.stop_confirm = None;
            cx.notify();
        }
    }

    pub fn call(&self) -> Option<&str> {
        self.call.as_deref()
    }

    pub fn turn(&self) -> Option<i64> {
        self.turn
    }

    /// La fenêtre secondaire est indépendante du volet actif de la fenêtre Agents.
    fn selected(&self, cx: &mut App) -> bool {
        let s = self.store.read(cx);
        if !s.session_connected(&self.task_id) {
            return false;
        }
        if !s.is_detached(&self.task_id)
            && (!AppMode::agents_open(cx) || s.view != View::Sessions || !s.context_open
                || s.shown_panes().get(s.active_pane()).map(String::as_str) != Some(self.task_id.as_ref()))
        {
            return false;
        }
        let tabs = ReviewTabs::global(cx).read(cx).tabs(&self.task_id);
        active_tab(&tabs).kind() == "mission"
    }

    /// Relu à l'ouverture, puis toutes les 2 s tant que l'onglet est affiché ; cachée, la
    /// relecture s'arrête et reprend aussitôt au retour (le rendu la relance).
    fn poll(&mut self, call: &MissionCall, window: &Window, cx: &mut Context<Self>) {
        let key = (call.call_id.clone(), call.turn);
        if !self.selected(cx) || !window.is_visible() {
            self.polling = None;
            self._poll = None;
            return;
        }
        if self.polling.as_ref() == Some(&key) {
            return;
        }
        if self.last.as_ref() != Some(&key) {
            // Un autre appel : sa confirmation et ses fichiers dépliés repartent de zéro.
            self.last = Some(key.clone());
            self.confirming = false;
            self.stop_confirm = None;
            self.open_files.clear();
            self.sheet_shown = None;
            self.scroll.set_offset(Default::default());
        }
        self.polling = Some(key.clone());
        let task = self.task_id.to_string();
        let missions = self.missions.clone();
        self._poll = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                // Le premier contrôle a lieu après le rendu qui a ouvert cet onglet.
                let Ok(Some((read, board))) = this.update_in(cx, |t, window, cx| {
                    if !window.is_visible() || !t.rendered.is_rendered(window) || !t.selected(cx) {
                        t.polling = None;
                        return None;
                    }
                    // Fenêtre active : pastille et toast ; sinon notification système (AC-5.9).
                    let route = if window.is_window_active() { AlertRoute::Foreground } else { AlertRoute::Background };
                    Some((
                        missions.update(cx, |m, cx| m.read(&task, &key.0, key.1, cx)),
                        missions.update(cx, |m, cx| m.read_board(&task, route, cx)),
                    ))
                }) else { break };
                read.await;
                board.await;
                cx.background_executor().timer(Duration::from_millis(MISSION_POLL_MS)).await;
            }
        }));
    }

    fn worker_of(&self, task: Option<&str>, cx: &App) -> Option<WorkerSession> {
        let store = self.store.read(cx);
        let id = task?;
        let view = store.tasks.get(id)?;
        Some(WorkerSession { state: view.state, asking: store.waiting(id) })
    }

    fn plan_rows(&self, call: &MissionCall, slot: &MissionSlot, view: &MissionView, cx: &App) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        let Some(plan) = view.plan.as_deref() else { return rows };
        let store = self.store.read(cx);
        let Some(control) = self.missions.read(cx).session_plan(&self.task_id, store.epoch) else { return rows };
        if let Some(error) = &control.error {
            rows.push(Self::error_line("mission-plan-error", &tr_format!("Plan status unavailable. {error}", "État du plan indisponible. {error}"), cx));
        }
        if let Some(error) = &control.action_error {
            rows.push(Self::error_line("mission-action-error", &tr_format!("Last request unconfirmed. {error}", "Dernière demande non confirmée. {error}"), cx));
        }
        let Some(state) = &control.state else { return rows };
        let t = cx.tokens();
        let th = ThreadTheme::get(cx);
        // US28 : la commande vise l'identité exacte du plan affiché (coordinateur, appel, plan, lien).
        let target = self.missions.read(cx).plan_target(store, &self.task_id, &mission_scope(&call.call_id, call.turn));
        let action = plan_action(view, state).filter(|_| store.plan_control_offered() && slot.error.is_none() && target.is_some());
        if action.is_some() || state.paused {
            let status = if state.paused { tr("Launches paused", "Lancements en pause") } else { tr("Upcoming launches", "Prochains lancements") };
            let missions = self.missions.clone();
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.0))
                            .items_center()
                            .justify_between()
                            .child(div().id("mission-plan-status").role(gpui_kit::Role::Label).aria_label(status)
                                .th_role(typography::LABEL, &th).text_color(t.fg).child(status).test_support())
                            .when_some(action, |d, action| {
                                let label = match (control.acting, action) {
                                    (Some(PlanAction::Pause), _) => tr("Pausing…", "Mise en pause…"),
                                    (Some(PlanAction::Resume), _) => tr("Resuming…", "Reprise…"),
                                    (Some(PlanAction::Stop), _) => tr("Stopping…", "Arrêt…"),
                                    (_, PlanAction::Pause) => tr("Pause", "Mettre en pause"),
                                    (_, PlanAction::Resume) => tr("Resume", "Reprendre"),
                                    // `plan_action` ne propose jamais l'arrêt : il passe par son accord distinct.
                                    (_, PlanAction::Stop) => tr("Stop plan…", "Arrêter le plan…"),
                                };
                                let target = target.clone();
                                d.child(outline_button("mission-plan-control", label, control.acting.is_some(), move |_, _, cx| {
                                    if let Some(target) = &target {
                                        missions.update(cx, |m, cx| m.command(target, action, cx)).detach();
                                    }
                                }, cx))
                            }),
                    )
                    .child(div().text_size(th.text(size::XS)).text_color(t.fg_muted)
                        .child(tr("Applies to all plans in this session. Running tasks will continue.", "Pour tous les plans de cette session. Les tâches en cours continuent.")))
                    .into_any_element(),
            );
        }
        for (index, hold) in state.holds.iter().filter(|h| h.plan == plan).enumerate() {
            let title = view.nodes.iter().find(|node| node.id == hold.node).map_or(hold.node.as_str(), |node| &node.title);
            let reason = hold_message(hold);
            rows.push(
                div()
                    .id(("mission-hold", index))
                    .role(gpui_kit::Role::Label)
                    .aria_label(format!("{title} · {reason}"))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .border_l_2()
                    .border_color(t.diag_warning)
                    .pl(px(8.0))
                    .child(div().text_color(t.fg).th_role(typography::LABEL, &th).child(title.to_owned()))
                    .child(div().text_size(th.text(size::XS)).text_color(t.fg_soft).child(reason))
                    .test_support()
                    .into_any_element(),
            );
        }
        rows
    }

    /// `id` : celui du nœud d'accessibilité (deux erreurs peuvent s'afficher à la fois).
    fn error_line(id: &'static str, text: &str, cx: &App) -> AnyElement {
        let t = cx.tokens();
        let th = ThreadTheme::get(cx);
        div()
            .id(id)
            .role(gpui_kit::Role::Label)
            .aria_label(text.to_string())
            .flex()
            .items_start()
            .gap(px(6.0))
            .text_size(th.text(size::XS))
            .text_color(t.diag_error)
            .child(div().mt(px(2.0)).flex_none().child(Icon::new(Lucide::CircleAlert).with_size(px(13.0))))
            .child(div().min_w_0().child(text.to_string()))
            .into_any_element()
    }

    fn node_sheet(&self, node: &MissionNode, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let th = ThreadTheme::get(cx);
        let store = self.store.read(cx);
        let worker = node.task.clone().filter(|id| store.tasks.contains_key(id));
        let texts = worker.as_ref().and_then(|id| store.logs.get(id))
            .map(|log| worker_messages(&log.entries, &node.prompt, 6)).unwrap_or_default();
        let muted = |s: String| div().text_size(th.text(size::XS)).text_color(t.fg_muted).child(s);
        div()
            .id("mission-sheet")
            .anchor_scroll(Some(self.sheet.clone()))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .border_t_1()
            .border_color(t.divider)
            .pt(px(12.0))
            .child(
                div()
                    .id("mission-node-title")
                    .role(gpui_kit::Role::Heading)
                    .aria_label(node.title.clone())
                    .th_role(typography::BOARD_SECTION_TITLE, &th)
                    .text_color(t.fg)
                    .child(node.title.clone())
                    .test_support(),
            )
            .when(!node.after.is_empty(), |d| d.child(muted(tr_format!("After {}", "Après {}", node.after.join(", ")))))
            .when(!node.prompt.is_empty(), |d| {
                d.child(ChatMarkdown::new("mission-prompt", bounded(&node.prompt, 4000).0).variant(Variant::User).task(worker.clone()))
            })
            .when(node.state == "uncertain", |d| {
                d.child(muted(tr(
                    "The log confirms the launch request. The worker may or may not have started.",
                    "Le journal confirme l'intention de lancement ; le démarrage du travailleur reste indéterminé.",
                ).into()))
            })
            .when_some(node.reason.as_ref(), |d, r| d.child(muted(bounded(r, 4000).0)))
            .when_some(node.checkpoint.as_ref(), |d, c| {
                d.child(
                    div()
                        .flex()
                        .text_size(th.text(size::XS))
                        .text_color(t.fg_muted)
                        .child(tr("Accepted checkpoint · ", "Checkpoint accepté · "))
                        .child(div().font_family(FONT_MONO).child(short_id(c))),
                )
            })
            .when_some(worker, |d, worker| {
                let store = self.store.clone();
                let from = self.task_id.clone();
                let target = worker.clone();
                d.child(div().flex().child(outline_button("open-worker", tr("Open worker session", "Ouvrir la session du travailleur"), false, move |_, _, cx| {
                    store.update(cx, |s, cx| s.open_related_session(&from, &target, cx));
                }, cx)))
                .when(!texts.is_empty(), |d| {
                    d.child(div().flex().flex_col().gap(px(6.0)).children(texts.into_iter().enumerate().map(|(i, (role, text))| {
                        let variant = if role == Role::User { Variant::User } else { Variant::Assistant };
                        div().rounded(px(6.0)).bg(th.card).px(px(10.0)).py(px(6.0)).min_w_0()
                            .child(ChatMarkdown::new(("mission-message", i), text).variant(variant).task(Some(worker.clone())))
                    })))
                })
            })
            .into_any_element()
    }

    fn file_diff(&self, i: usize, file: &FileChange, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let th = ThreadTheme::get(cx);
        let open = self.open_files.contains(&file.path);
        let path = file.path.clone();
        div()
            .rounded(px(6.0))
            .border_1()
            .border_color(t.hairline)
            .child(
                div()
                    .id(("candidate-file", i))
                    .role(gpui_kit::Role::Button)
                    .aria_label(file.path.clone())
                    .aria_expanded(open)
                    .flex()
                    .control(Control::LG, (28.0, 6.0), cx)
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .text_size(th.text(size::XS))
                    .text_color(t.fg_soft)
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.open_files.remove(&path) {
                            this.open_files.insert(path.clone());
                        }
                        cx.notify();
                    }))
                    .child(Icon::new(if open { Lucide::ChevronDown } else { Lucide::ChevronRight }).with_size(px(12.0)))
                    .child(div().min_w_0().flex_1().truncate().font_family(FONT_MONO).child(file.path.clone()))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .gap(px(4.0))
                            .th_role(typography::CAPTION.mono(), &th)
                            .child(div().text_color(t.git_added).child(format!("+{}", file.add)))
                            .child(div().text_color(t.git_deleted).child(format!("−{}", file.del))),
                    ),
            )
            .when(open, |d| {
                if file.binary {
                    d.child(div().border_t_1().border_color(t.hairline).px(px(8.0)).py(px(6.0)).text_size(th.text(size::XS)).text_color(t.fg_muted).child(tr("Binary file.", "Fichier binaire.")))
                } else {
                    d.child(
                        div()
                            .id(("candidate-diff", i))
                            .max_h(px(288.0))
                            .overflow_scroll()
                            .border_t_1()
                            .border_color(t.hairline)
                            .py(px(4.0))
                            .th_role(typography::CODE_INLINE, &th)
                            .children(file.lines.iter().map(|line| {
                                let (bg, fg, mark) = match line.kind {
                                    DiffKind::Add => (Some(t.diff_inserted), t.diff_inserted_fg, "+"),
                                    DiffKind::Del => (Some(t.diff_deleted), t.diff_deleted_fg, "-"),
                                    DiffKind::Context => (None, t.fg_soft, " "),
                                };
                                div().px(px(8.0)).whitespace_nowrap().when_some(bg, |d, bg| d.bg(bg)).text_color(fg).child(format!("{mark} {}", line.text))
                            })),
                    )
                }
            })
            .into_any_element()
    }

    fn assembly(&self, window: &Window, call: &MissionCall, view: &MissionView, slot: &MissionSlot, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let th = ThreadTheme::get(cx);
        let Some(plan) = view.plan.clone() else { return div().into_any_element() };
        let section = div().flex().flex_col().gap(px(8.0)).border_t_1().border_color(t.divider).pt(px(12.0));
        if !view.automatic {
            let manual = manual_plan_text();
            return section
                .text_size(th.text(size::XS))
                .text_color(t.fg_muted)
                .child(div().id("assembly-manual").role(gpui_kit::Role::Label).aria_label(manual).child(manual).test_support())
                .into_any_element();
        }
        let busy = slot.acting.is_some();
        let task = self.task_id.to_string();
        let call_id = mission_scope(&call.call_id, call.turn);
        let missions = self.missions.clone();
        let proposal = slot.proposal.clone();
        let candidate = candidate_of(proposal.as_ref());
        let mut out = section;
        if slot.lost {
            let lost = tr(
                "The harness response was lost. The worktree status will be checked before the next attempt.",
                "La réponse du harness s'est perdue : l'état du worktree est relu avant tout nouvel essai.",
            );
            out = out.child(div().id("assembly-lost").role(gpui_kit::Role::Label).aria_label(lost).text_size(th.text(size::XS)).text_color(t.fg_muted).child(lost));
        }
        if let Some(error) = &slot.action_error {
            let (m, task, call_id, plan) = (missions.clone(), task.clone(), call_id.clone(), plan.clone());
            let label = if slot.retry == Some(AssemblyStep::Recover) { tr("Recheck status", "Relire l'état") } else { tr("Retry", "Réessayer") };
            out = out.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(Self::error_line("assembly-error", error, cx))
                    .child(div().flex().child(outline_button("assembly-retry", label, busy, move |_, _, cx| {
                        m.update(cx, |m, cx| m.retry(&task, &call_id, &plan, cx)).detach();
                    }, cx))),
            );
        }
        match proposal {
            Some(proposal) => {
                let files = proposal.files.clone();
                out = out
                    .child(
                        div()
                            .flex()
                            .text_size(th.text(size::XS))
                            .text_color(t.fg_muted)
                            .child(tr("Candidate · ", "Candidat · "))
                            .child(div().font_family(FONT_MONO).child(short_id(&candidate))),
                    )
                    .child(div().flex().flex_col().gap(px(4.0)).children(files.iter().take(SHOWN_FILES).enumerate().map(|(i, f)| self.file_diff(i, f, cx))))
                    .when(proposal.truncated || files.len() > SHOWN_FILES, |d| {
                        d.child(div().text_size(th.text(size::XS)).text_color(t.fg_muted).child(tr("Partial file list.", "Liste de fichiers partielle.")))
                    });
                if self.confirming {
                    let (m, task, call_id) = (missions.clone(), task.clone(), call_id.clone());
                    let cancel_focused = self.cancel.is_focused(window);
                    let question = assembly_text(&plan, &candidate, files.len());
                    out = out.child(
                        div()
                            .id("assembly-confirm")
                            .role(gpui_kit::Role::Alert)
                            .aria_label(question.clone())
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(t.hairline)
                            .bg(t.raised)
                            .p(px(10.0))
                            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                                if e.keystroke.key == "escape" {
                                    cx.stop_propagation();
                                    this.confirming = false;
                                    cx.notify();
                                }
                            }))
                            .child(div().text_size(th.text(size::XS)).line_height(th.text(typography::leading::ROW_PX)).text_color(t.fg_soft).child(question))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .id("assembly-cancel")
                                            .role(gpui_kit::Role::Button)
                                            .aria_label(tr("Cancel", "Annuler"))
                                            .track_focus(&self.cancel)
                                            .flex()
                                            .items_center()
                                            .control(Control::LG, (28.0, 6.0), cx)
                                            .border_1()
                                            .border_color(if cancel_focused { th.ring } else { gpui_kit::transparent_black().into() })
                                            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                                                if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                                                    cx.stop_propagation();
                                                    this.confirming = false;
                                                    cx.notify();
                                                }
                                            }))
                                            .px(px(12.0))
                                            .th_role(typography::BUTTON_SM, &th)
                                            .text_color(t.fg_soft)
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.confirming = false;
                                                cx.notify();
                                            }))
                                            .child(tr("Cancel", "Annuler")),
                                    )
                                    .child(solid_button("assembly-do", tr("Assemble", "Assembler"), false, cx.listener(move |this, _, _, cx| {
                                        this.confirming = false;
                                        m.update(cx, |m, cx| m.materialize(&task, &call_id, cx)).detach();
                                        cx.notify();
                                    }), cx)),
                            ),
                    );
                } else {
                    let label = match slot.acting {
                        Some(step @ (AssemblyStep::Materialize | AssemblyStep::Recover)) => acting_label(step),
                        _ => tr("Assemble in worktree", "Assembler dans le worktree"),
                    };
                    out = out.child(div().flex().child(solid_button("assembly-open", label, busy || slot.lost, cx.listener(|this, _, window, cx| {
                        this.confirming = true;
                        window.focus(&this.cancel, cx);
                        cx.notify();
                    }), cx)));
                }
            }
            None if assembly_ready(view) => {
                let label = slot.acting.map(acting_label).unwrap_or(tr("Preview assembly", "Prévisualiser l'assemblage"));
                out = out.child(div().flex().child(outline_button("assembly-propose", label, busy, move |_, _, cx| {
                    missions.update(cx, |m, cx| m.propose(&task, &call_id, &plan, cx)).detach();
                }, cx)));
            }
            None => {
                out = out.child(div().text_size(th.text(size::XS)).text_color(t.fg_muted).child(tr(
                    "Accept all tasks to preview assembly.",
                    "L'assemblage se prévisualise une fois chaque tâche acceptée.",
                )));
            }
        }
        out.into_any_element()
    }

    /// Le choix garde ensemble le tour et l'identifiant. Un menu ouvert avant
    /// de quitter l'onglet n'a plus autorité sur la navigation.
    fn picker(&self, calls: &[MissionCall], shown: Option<&MissionCall>, cx: &mut Context<Self>) -> AnyElement {
        let options = calls.iter().enumerate().map(|(i, c)| SelectOption::new(i.to_string(), call_option(c))).collect();
        let current = shown.and_then(|shown| calls.iter().position(|c| c == shown)).map(|i| i.to_string().into());
        let picks: Vec<_> = calls.iter().map(|c| (c.call_id.clone(), c.turn)).collect();
        let task = self.task_id.clone();
        let tabs = ReviewTabs::global(cx);
        let before = active_tab(&tabs.read(cx).tabs(&task)).clone();
        let epoch = self.store.read(cx).epoch;
        let view = cx.weak_entity();
        let select = FieldSelect::new("mission-pick", options, current, move |value, window, cx| {
            let Some((id, turn)) = value.parse::<usize>().ok().and_then(|i| picks.get(i)) else { return };
            let Some(tab) = view.upgrade() else { return };
            let ready = tab.update(cx, |t, cx| {
                t.rendered.is_rendered(window) && t.store.read(cx).epoch == epoch && t.selected(cx)
                    && active_tab(&tabs.read(cx).tabs(&task)) == &before
            });
            if ready {
                open_mission(&task, id, *turn, cx);
            }
        }).name("Mission").placeholder(tr("Select a mission", "Choisir une mission"));
        let th = ThreadTheme::get(cx);
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().flex_none().text_size(th.text(size::XS)).text_color(cx.tokens().fg_muted).child("Mission"))
            .child(div().min_w_0().flex_1().child(select))
            .into_any_element()
    }

    fn inspector(&mut self, window: &mut Window, call: &MissionCall, calls: &[MissionCall], cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let th = ThreadTheme::get(cx);
        self.poll(call, window, cx);
        let slot = self.missions.read(cx).slot_at(&self.task_id, &call.call_id, call.turn, self.store.read(cx).epoch).clone();
        let task = self.task_id.to_string();
        let head: AnyElement = if calls.len() > 1 {
            self.picker(calls, Some(call), cx)
        } else {
            div()
                .id("mission-title")
                .role(gpui_kit::Role::Heading)
                .aria_label(call.title.clone())
                .th_role(typography::BOARD_SECTION_TITLE, &th)
                .text_color(t.fg)
                .child(call.title.clone())
                .into_any_element()
        };
        let mut out = div().flex().flex_col().flex_none().gap(px(12.0)).child(head);
        // La mission pilotée (instantané lu) d'abord ; le journal de l'ancien panneau suit.
        let board = self.missions.read(cx).board(&self.task_id).cloned().filter(|b| b.live());
        match &board {
            Some(board) => out = out.child(self.board_section(board, window, cx)),
            None => {
                self.confirm_cancel = false;
                self.confirm_stop = false;
            }
        }
        if let Some(error) = &slot.error {
            out = out.child(Self::error_line("mission-error", error, cx));
        }
        if let Some(error) = &slot.workers_error {
            out = out.child(Self::error_line("mission-workers-error", &tr_format!(
                "Worker status unavailable. {error}",
                "État des travailleurs indisponible. {error}"
            ), cx));
        }
        match &slot.view {
            None => {
                if slot.error.is_none() {
                    let loading = tr("Reading log…", "Lecture du journal…");
                    out = out.child(div().id("mission-loading").role(gpui_kit::Role::Label).aria_label(loading).text_size(th.text(size::XS)).text_color(t.fg_muted).child(loading));
                }
            }
            Some(view) if view.nodes.is_empty() => {
                let none = tr("No launches logged for this call.", "Aucun lancement journalisé pour cet appel.");
                out = out.child(div().id("mission-no-launch").role(gpui_kit::Role::Label).aria_label(none).text_size(th.text(size::XS)).text_color(t.fg_muted).child(none));
            }
            Some(view) => {
                // Mission pilotée : la pause passe par son tableau, pas par l'ancien contrôle du plan.
                if board.is_none() {
                    out = out.children(self.plan_rows(call, &slot, view, cx));
                }
                let selected = view.nodes.iter().find(|n| Some(&n.id) == slot.selected.as_ref()).cloned();
                let rows: Vec<AnyElement> = view
                    .nodes
                    .iter()
                    .enumerate()
                    .map(|(i, node)| {
                        let worker = slot.workers_enabled.is_none().then(|| self.worker_of(node.task.as_deref(), cx)).flatten();
                        let label = node_label(node, worker);
                        let color = match node.state.as_str() {
                            "done" => t.git_added,
                            "failed" | "interrupted" => t.diag_error,
                            "uncertain" | "waiting_for_user" => t.diag_warning,
                            "working" if worker.is_some_and(|w| w.asking) => t.diag_warning,
                            _ if node.reason.is_some() => t.diag_warning,
                            _ => t.fg_muted,
                        };
                        let active = Some(&node.id) == slot.selected.as_ref();
                        let (missions, store, task, call_id, node_id, worker) =
                            (self.missions.clone(), self.store.clone(), task.clone(), mission_scope(&call.call_id, call.turn), node.id.clone(), node.task.clone());
                        Button::new(("mission-node", i))
                            .accessibility_label(format!("{} · {label}", node.title))
                            .aria_selected(active)
                            .aria_expanded(active)
                            .focus_visible(move |d| d.shadow(vec![focus_ring(t.accent)]))
                            .flex()
                            .min_h(px(32.0))
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .rounded(px(6.0))
                            .px(px(10.0))
                            .py(px(6.0))
                            .cursor_pointer()
                            .when(active, |d| d.bg(th.accent))
                            .hover(move |s| s.bg(th.accent))
                            .on_click(move |_, _, cx| {
                                let next = if active { None } else { Some(node_id.clone()) };
                                missions.update(cx, |m, cx| m.select(&task, &call_id, next, cx));
                                if !active && let Some(w) = &worker && store.read(cx).session_connected(w) {
                                    store.update(cx, |s, cx| s.load_transcript(w, false, cx)).detach();
                                }
                            })
                            .child(div().min_w_0().truncate().text_color(t.fg).child(node.title.clone()))
                            .child(div().flex_none().th_role(typography::CAPTION, &th).text_color(color).child(label))
                            .into_any_element()
                    })
                    .collect();
                out = out.child(div().flex().flex_col().gap(px(2.0)).children(rows));
                if let Some(node) = selected {
                    // L’ancre n’existe qu’une fois la fiche montée. Son premier
                    // chargement peut agrandir le contenu, les relectures périodiques
                    // doivent ensuite conserver la position de lecture.
                    let loaded = node.task.as_ref().and_then(|id| self.store.read(cx).logs.get(id)).is_some_and(|l| l.loaded);
                    let key = (node.id.clone(), loaded);
                    if self.sheet_shown.as_ref() != Some(&key) {
                        self.sheet_shown = Some(key);
                        self.sheet.scroll_to(window, cx);
                    }
                    out = out.child(self.node_sheet(&node, cx));
                } else {
                    self.sheet_shown = None;
                }
                // Après les tâches : l'ordre de tabulation de l'inspecteur reste celui de DEV-INS-8.
                out = out.children(self.departures_panel(call, cx));
                // US33 : indépendant de l'ancienne méthode, jamais appelée par cette section. Sous une
                // mission pilotée vivante, son tableau gouverne (comme pour le contrôle du plan) : le
                // mode manuel n'y est pas répété, le déroulé d'un hôte capable reste montré.
                if call.plan && view.plan.is_some() && (board.is_none() || self.assemblies.read(cx).host_active()) {
                    out = out.children(self.assembly_panel(call, view, cx));
                }
                if call.plan && view.plan.is_some() && assembly_offered(self.store.read(cx)) {
                    out = out.child(self.assembly(window, call, view, &slot, cx));
                } else {
                    self.confirming = false;
                }
            }
        }
        out.into_any_element()
    }
}

impl Render for MissionTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let th = ThreadTheme::get(cx);
        let entries = self.store.read(cx).logs.get(self.task_id.as_ref()).map(|l| l.entries.as_slice()).unwrap_or_default();
        let calls = mission_calls(entries);
        let chosen = match (self.call.as_deref(), self.turn) {
            (Some(id), Some(turn)) => calls.iter().find(|c| c.call_id == id && c.turn == Some(turn)),
            (Some(id), None) => calls.iter().find(|c| c.call_id == id && c.turn.is_none())
                .or_else(|| chosen_call(&calls, Some(id))),
            (None, _) => calls.last(),
        };
        let body = match chosen {
            Some(call) => self.inspector(window, call, &calls, cx),
            None => {
                self.polling = None;
                self._poll = None;
                let empty = if self.call.is_some() && self.store.read(cx).session_connected(&self.task_id) {
                    tr(
                        "This mission is not in the conversation yet.",
                        "Cette mission n’est pas encore visible dans le fil.",
                    ).into()
                } else {
                    empty_message(self.store.read(cx), &self.task_id)
                };
                let mut waiting = div().flex().flex_col().gap(px(12.0));
                if !calls.is_empty() {
                    waiting = waiting.child(self.picker(&calls, None, cx));
                }
                waiting.child(div()
                    .id("mission-empty")
                    .role(gpui_kit::Role::Label)
                    .aria_label(empty.clone())
                    .m_auto()
                    .max_w(px(352.0))
                    .text_center()
                    .th_role(typography::BODY, &th)
                    .text_color(t.fg_muted)
                    .child(empty)
                    .test_support())
                    .into_any_element()
            }
        };
        div()
            .id("mission-tab")
            .track_focus(&self.rendered)
            .tab_stop(false)
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .size_full()
            .overflow_y_scroll()
            .px(px(12.0))
            .py(px(12.0))
            .th_role(typography::BODY, &th)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{AppContext as _, test::TestWindowExt as _};
    use inser_agents::harness::mock::MockHarness;
    use serde_json::json;

    pub(super) const ID: &str = "desk-exemple";

    fn call(id: &str, turn: Option<i64>) -> MissionCall {
        MissionCall { call_id: id.into(), turn, plan: true, title: "Plan".into(), total: 2, ts: 0 }
    }

    #[test]
    fn appel_montre() {
        let calls = [call("a", Some(1)), call("b", Some(2))];
        assert_eq!(chosen_call(&calls, None).map(|c| c.call_id.as_str()), Some("b"));
        assert_eq!(chosen_call(&calls, Some("a")).map(|c| c.call_id.as_str()), Some("a"));
        assert!(chosen_call(&calls, Some("zz")).is_none());
        assert!(chosen_call(&[], None).is_none());
        assert_eq!(call_option(&calls[0]), "Plan · turn 1");
        assert_eq!(call_option(&call("c", None)), "Plan");
    }

    #[test]
    fn assemblage_seulement_si_le_harness_le_propose() {
        use inser_agents::store::HarnessLink;
        let mut store = AgentsStore::empty();
        assert!(!assembly_offered(&store));
        // AC-5.1 : sans inventaire, aucun protocole ne prouve l'assemblage (RPC 2 compris).
        store.link = HarnessLink::Ready;
        for rpc in [None, Some(1), Some(2), Some(4)] {
            store.rpc_protocol = rpc;
            assert!(!assembly_offered(&store), "RPC {rpc:?}");
        }
        store.harness_methods = Some(HashSet::from(["harness_journal".into()]));
        assert!(!assembly_offered(&store));
        store.harness_methods = Some(HashSet::from(["harness_plan_assembly".into()]));
        assert!(assembly_offered(&store));
        store.link = HarnessLink::Connecting { attempt: 1 };
        assert!(!assembly_offered(&store));
    }

    #[test]
    fn les_plans_retires_ou_termines_ne_repartent_pas() {
        let mut view = MissionView {
            plan: Some("p1".into()),
            nodes: vec![MissionNode::default()],
            ..Default::default()
        };
        let mut state = PlanControlState { paused: true, holds: vec![PlanHold {
            plan: "p1".into(), node: "tests".into(), state: "retired".into(), reason: "retired".into(), action: String::new(),
        }] };
        assert_eq!(plan_action(&view, &state), None);
        assert!(hold_message(&state.holds[0]).contains("new plan"));
        state.holds[0].plan = "p2".into();
        assert_eq!(plan_action(&view, &state), Some(PlanAction::Resume));
        view.nodes[0].state = "done".into();
        assert_eq!(plan_action(&view, &state), None);
    }

    pub(super) fn mission_window(cx: &mut gpui_kit::TestAppContext) -> (gpui_kit::AnyWindowHandle, MockHarness, Entity<MissionTab>) {
        use std::sync::Arc;
        use gpui_kit::{Bounds, WindowBounds, WindowOptions, size};
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{HarnessClient, mock::MockOptions, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::{HarnessLink, TaskLog};

        cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            crate::init(cx);
            let mock = MockHarness::new(MockOptions::instant());
            mock.set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(async { Ok(json!([
                {"taskId":ID,"turn":1,"seq":1,"tsMs":1,"kind":"plan.declared",
                    "payload":{"plan":"p1","toolId":"appel","nodes":[{"id":"a","title":"Vérifications"}]}},
                {"taskId":ID,"turn":1,"seq":2,"tsMs":2,"kind":"worker.spawned",
                    "payload":{"plan":"p1","toolId":"appel","node":"a","task":"desk-exemple-w1"}}
            ])) }))));
            mock.set_override("harness_workers", Some(Arc::new(|_, _| Box::pin(async { Ok(json!({
                "enabled":true, "workers":[{"taskId":"desk-exemple-w1","title":"Vérifications","engine":"codex","state":"waiting_for_user"}],
                "plan":{"paused":false,"holds":[{"plan":"p1","node":"a","state":"held","reason":"Dépendance manquante.","action":"Fix"}]}
            })) }))));
            mock.set_override("harness_plan_control", Some(Arc::new(|_, _| Box::pin(async { Ok(json!({"paused":true})) }))));
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.workers_protocol = Some(1);
                s.plan_control_protocol = Some(1);
                s.rpc_protocol = Some(4);
                s.panes = vec![ID.into()];
                s.view = View::Sessions;
                s.tasks.insert(ID.into(), serde_json::from_value(json!({
                    "taskId":ID,"repo":"/projet","engine":"codex","state":"running"
                })).unwrap());
                let entry = serde_json::from_value(json!({
                    "v":1,"seq":1,"turn":1,"tsMs":1,"role":"assistant",
                    "content":[{"type":"tool_use","id":"appel","name":"plan_tasks","executor":"harness"}]
                })).unwrap();
                s.logs.insert(ID.into(), TaskLog { loaded: true, entries: vec![entry], ..Default::default() });
                s
            });
            AgentsStore::set_global(cx, store);
            open_mission(ID, "appel", Some(1), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(340.0), px(520.0)) })),
                ..Default::default()
            };
            let (window, tab) = gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| MissionTab::new(ID, None, window, cx))).unwrap();
            (window, mock, tab)
        })
    }

    #[test]
    fn dev_ins_222_ne_pas_montrer_un_autre_appel_en_attendant_le_bon() {
        let calls = [call("commun", Some(3)), call("autre", Some(3))];
        assert!(chosen_call(&calls, Some("en-attente")).is_none());
    }

    #[gpui_kit::test]
    fn dev_ins_222_la_derniere_mission_est_portion_au_tour_quatre(cx: &mut gpui_kit::TestAppContext) {
        use std::sync::Arc;
        let (window, mock, tab) = mission_window(cx);
        let spawn = |seq: i64, turn: i64, id: &str, title: &str| serde_json::from_value(json!({
            "v":1,"seq":seq,"turn":turn,"tsMs":seq,"role":"assistant",
            "content":[{"type":"tool_use","id":id,"name":"spawn_task","input":{"title":title},"executor":"harness"}]
        })).unwrap();
        mock.set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(async { Ok(json!([
            {"taskId":ID,"turn":4,"seq":490,"tsMs":490,"kind":"worker.spawned","payload":{"toolId":"commun","task":"w3","title":"Portion"}},
            {"taskId":ID,"turn":3,"seq":357,"tsMs":357,"kind":"worker.spawned","payload":{"toolId":"autre","task":"w2","title":"Cumul"}},
            {"taskId":ID,"turn":3,"seq":342,"tsMs":342,"kind":"worker.spawned","payload":{"toolId":"commun","task":"w1","title":"Calcul"}}
        ])) }))));
        cx.update(|cx| {
            AgentsStore::global(cx).update(cx, |s, cx| {
                s.logs.get_mut(ID).unwrap().entries = vec![
                    spawn(337, 3, "commun", "Calcul"),
                    spawn(349, 3, "autre", "Cumul"),
                ];
                cx.notify();
            });
            open_mission(ID, "commun", Some(4), cx);
            tab.update(cx, |t, cx| t.set_call_at(Some("commun".into()), Some(4), cx));
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find(("mission-node", 0usize)).is_none());
            assert!(w.find("mission-empty").label().unwrap().contains("not in the conversation"));
            AgentsStore::global(cx).update(cx, |s, cx| {
                s.logs.get_mut(ID).unwrap().entries.push(spawn(485, 4, "commun", "Portion"));
                cx.notify();
            });
        }).unwrap();
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let node = w.find(("mission-node", 0usize));
            let name = node.label().unwrap();
            assert!(name.starts_with("Portion ·"), "{name}");
            // Le menu relie chacun de ses trois choix à son tour, même quand
            // deux identifiants d'outils sont strictement identiques.
            w.blur(cx);
            w.render_frame(cx);
            w.press("tab", cx);
            for (key, id, turn) in [("up", "autre", 3), ("up", "commun", 3), ("down", "autre", 3), ("down", "commun", 4)] {
                w.press(key, cx);
                let tabs = ReviewTabs::global(cx).read(cx).tabs(ID);
                assert_eq!(active_tab(&tabs), &inser_agents::review::tabs::ReviewTab::Mission { call: Some(id.into()), turn: Some(turn) });
                tab.update(cx, |t, cx| t.set_call_at(Some(id.into()), Some(turn), cx));
                w.render_frame(cx);
            }
            // Une relecture partielle perd momentanément le tour 4. L'utilisateur
            // choisit Calcul avant le retour de Portion dans le fil.
            let store = AgentsStore::global(cx);
            let late = store.update(cx, |s, cx| {
                let entry = s.logs.get_mut(ID).unwrap().entries.pop().unwrap();
                cx.notify();
                entry
            });
            w.render_frame(cx);
            assert!(w.try_find(("mission-node", 0usize)).is_none());
            w.blur(cx);
            w.render_frame(cx);
            w.press("tab", cx);
            w.press("down", cx);
            let tabs = ReviewTabs::global(cx).read(cx).tabs(ID);
            assert_eq!(active_tab(&tabs), &inser_agents::review::tabs::ReviewTab::Mission { call: Some("commun".into()), turn: Some(3) });
            tab.update(cx, |t, cx| t.set_call_at(Some("commun".into()), Some(3), cx));
            store.update(cx, |s, cx| {
                s.logs.get_mut(ID).unwrap().entries.push(late);
                cx.notify();
            });
            w.render_frame(cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find(("mission-node", 0usize)).label().unwrap().starts_with("Calcul ·"));
            assert_eq!(tab.read(cx).turn(), Some(3));
        }).unwrap();
    }

    #[gpui_kit::test]
    fn mission_rpc4_affiche_blocage_et_pause_uniquement_dans_l_onglet_actif(cx: &mut gpui_kit::TestAppContext) {
        let (window, mock, _) = mission_window(cx);
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find(("mission-hold", 0usize)).label().unwrap().contains("Dépendance manquante"));
            assert_eq!(w.find(("mission-node", 0usize)).label(), Some("Vérifications · Waiting for an answer"));
            assert_eq!(w.find("mission-plan-control").label(), Some("Pause"));
            w.click("mission-plan-control", cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("mission-plan-control").label(), Some("Resume"));
            w.press("tab", cx);
            if w.find("mission-plan-control").focused() == Some(true) {
                w.press("tab", cx);
            }
            assert_eq!(w.find(("mission-node", 0usize)).focused(), Some(true));
            w.press("enter", cx);
            assert_eq!(w.find("mission-node-title").label(), Some("Vérifications"));
            w.press("enter", cx);
            assert!(w.try_find("mission-node-title").is_none());
            AppMode::set_agents_open(cx, false);
        }).unwrap();
        cx.executor().advance_clock(Duration::from_secs(5));
        cx.run_until_parked();
        assert_eq!(mock.calls_to("harness_workers").len(), 1);
        assert_eq!(mock.calls_to("harness_plan_control"), [json!({"taskId":ID,"action":"pause"})]);
    }

    #[gpui_kit::test]
    fn ouvrir_le_travailleur_depuis_la_mission_detachee_la_laisse_en_place(cx: &mut gpui_kit::TestAppContext) {
        const WORKER: &str = "desk-exemple-w1";
        let (window, _, _) = mission_window(cx);
        let store = cx.update(AgentsStore::global);
        let (main, _events) = crate::main_activations(&store, cx);
        store.update(cx, |s, cx| {
            let mut worker = s.tasks[ID].clone();
            worker.task_id = WORKER.into();
            s.tasks.insert(WORKER.into(), worker);
            s.logs.entry(WORKER.into()).or_default().loaded = true;
            assert!(s.detach_session(ID, cx));
        });
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click(("mission-node", 0usize), cx);
            w.click("open-worker", cx);
        }).unwrap();
        cx.run_until_parked();
        assert_eq!(main.get(), 1);
        assert!(store.read_with(cx, |s, _| s.is_detached(ID) && s.shown_panes() == [WORKER]));
    }

    /// AC-5.1 : un plan manuel le dit sans renvoyer au drapeau retiré `plan.auto-advance` ; sans
    /// annonce de l'assemblage, la section n'apparaît pas.
    #[gpui_kit::test]
    fn plan_manuel_sans_renvoi_au_drapeau_retire(cx: &mut gpui_kit::TestAppContext) {
        let (window, mock, _) = mission_window(cx);
        let store = cx.update(AgentsStore::global);
        store.update(cx, |s, cx| assert!(s.detach_session(ID, cx)));
        let render = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window, |_, w, cx| {
                w.resize(gpui_kit::size(px(740.0), px(900.0)));
                w.render_frame(cx);
            }).unwrap();
            cx.run_until_parked();
        };
        render(cx);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("assembly-manual").is_none(), "assemblage non annoncé : section absente");
            assert!(w.try_find("open-flags").is_none());
        }).unwrap();

        store.update(cx, |s, cx| {
            s.harness_methods = Some(["harness_plan_assembly", "harness_journal", "harness_workers", "harness_plan_state", "harness_plan_control"]
                .into_iter().map(String::from).collect());
            cx.notify();
        });
        assert!(store.read_with(cx, |s, _| assembly_offered(s)));
        render(cx);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let manual = w.find("assembly-manual").label().map(str::to_string).expect("notice du plan manuel");
            assert_eq!(manual, manual_plan_text());
            assert!(!manual.contains("auto-advance"), "{manual}");
            assert!(w.try_find("open-flags").is_none());
            assert!(w.try_find("assembly-propose").is_none());
        }).unwrap();
        assert!(mock.calls_to("harness_plan_assembly").is_empty());
        // Le texte source ne cite plus le drapeau retiré, dans aucune langue.
        assert!(!include_str!("mission_tab.rs").contains(concat!("plan.auto", "-advance flag")));
        assert!(!include_str!("mission_tab.rs").contains(concat!("drapeau plan.auto", "-advance")));
    }

    #[gpui_kit::test]
    fn mission_detachee_ne_relit_que_dans_sa_fenetre_visible(cx: &mut gpui_kit::TestAppContext) {
        let (window, mock, tab) = mission_window(cx);
        let store = cx.update(AgentsStore::global);
        store.update(cx, |s, cx| {
            assert!(s.detach_session(ID, cx));
            s.set_context_open(false, cx);
            s.show_board(cx);
        });
        cx.update(|cx| AppMode::set_agents_open(cx, false));
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.run_until_parked();
        let reads = || mock.calls_to("harness_workers").len();
        let tick = |cx: &mut gpui_kit::TestAppContext| {
            cx.executor().advance_clock(Duration::from_millis(MISSION_POLL_MS + 1));
            cx.run_until_parked();
        };
        assert_eq!(reads(), 1);
        tick(cx);
        assert_eq!(reads(), 2);

        // La même entité reste en cache, sans apparaître dans l'image courante.
        cx.update_window(window, |_, w, cx| {
            w.replace_root(cx, |_, _| gpui_kit::Empty);
            w.render_frame(cx);
        }).unwrap();
        tick(cx);
        tick(cx);
        assert_eq!(reads(), 2);
        cx.update_window(window, |_, w, cx| {
            w.replace_root(cx, |w, cx| gpui_kit::base::Root::new(tab.clone(), w, cx));
            w.render_frame(cx);
        }).unwrap();
        cx.run_until_parked();
        assert_eq!(reads(), 3);
        assert!(store.read_with(cx, |s, _| s.is_detached(ID) && !s.context_open && s.view == View::Board));
    }

    #[gpui_kit::test]
    async fn dev_ins_228_mission_du_travailleur_apres_retrait_du_coordinateur(cx: &mut gpui_kit::TestAppContext) {
        use std::sync::Arc;
        let (_window, mock, _tab) = mission_window(cx);
        let id = "desk-exemple-w1";
        mock.set_override("harness_journal", Some(Arc::new(move |params, mock| {
            if params["kind"] == "task.created" && params["taskId"].is_null() {
                return Box::pin(async move { Ok(json!([{
                    "taskId":id, "kind":"task.created", "seq":1, "tsMs":1,
                    "payload":{"repo":"/exemple","engine":"claude","instance":"claude","inPlace":false,
                        "worker":{"coordinator":ID,"title":"Somme"}}
                }])) });
            }
            mock.real_call("harness_journal", params)
        })));
        let store = cx.update(AgentsStore::global);
        store.update(cx, |s, cx| s.connect(cx)).await;
        cx.run_until_parked();
        store.update(cx, |s, _| {
            assert!(s.session_connected(id));
            assert!(empty_message(s, id).contains("coordinator is no longer listed"));
            s.tasks.insert(ID.into(), inser_agents::harness::TaskView { task_id: ID.into(), ..s.tasks[id].clone() });
            assert!(empty_message(s, id).contains("Open the coordinator"));
            s.tasks.shift_remove(ID);
        });
        assert!(!cx.update(|cx| crate::thread::timeline::mission_card::ensure_read(id, cx)));
    }

    #[test]
    fn mission_vide_distingue_session_absente_et_capacites() {
        use inser_agents::harness::{PermissionMode, Placement};
        use inser_agents::store::HarnessLink;
        let mut store = AgentsStore::empty();
        assert!(empty_message(&store, NO_SESSION).contains("Open a session"));
        let task = serde_json::from_value(serde_json::json!({
            "taskId":"a","repo":"/exemple","engine":"codex","state":"idle"
        })).unwrap();
        store.tasks.insert("a".into(), task);
        assert!(empty_message(&store, "a").contains("Reconnect"));
        store.link = HarnessLink::Ready;
        store.rpc_protocol = Some(4);
        assert!(!empty_message(&store, "a").contains("Settings"));
        let meta = store.meta.entry("a".into()).or_default();
        meta.placement = Some(Placement::Worktree);
        meta.mode = Some(PermissionMode::Auto);
        assert!(empty_message(&store, "a").contains("unavailable"));
    }

    #[test]
    fn confirmation_d_assemblage() {
        let one = assembly_text("p1", "0123456789abcdef", 1);
        assert!(one.contains("from plan p1 (candidate 0123456789ab) to this session’s worktree, then creates a checkpoint. This affects 1 file."), "{one}");
        assert!(assembly_text("p1", "c", 3).contains("This affects 3 files."));
        assert_eq!(acting_label(AssemblyStep::Propose), "Preparing candidate…");
    }
}
