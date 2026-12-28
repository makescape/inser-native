//! US40 · « Règles programmées » : le nouveau contrat, distinct des planifications de l'ancien
//! écran. Le registre appartient au service ; la page le pilote par une [`Console`].
//!
//! - Recette visuelle (`automation`, `INSER_HARNESS=mock`, `INSER_MOCK_SCHEDULE=us40`) : console du
//!   double strict, horloge contrôlée et dossier temporaire neuf ; aucune exécution réelle.
//! - Service en arrière-plan dont le Kernel admet un départ par clé (US61) : la page lit le registre
//!   du propriétaire et lui envoie chaque geste (`harness_rules`), hors du fil graphique.
//! - Sinon : aucune console. La page montre l'état du service US39, lu sans rien lancer, avec un
//!   bouton pour démarrer celui qui est arrêté, et pourquoi rien ne part ; elle permet de
//!   rédiger et simuler hors ligne (brouillons gardés dans cette fenêtre seulement) et présente le
//!   bilan de migration des anciennes planifications, désactivé.
//!
//! Aucun appel aux anciennes méthodes : la page historique garde seule son transport.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _, Render, Rgba,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use inser_agents::defaults::offered_engines;
use inser_agents::derive::repo_name;
use inser_agents::settings::schedules::rules::{
    CapabilityLines, HistoryLine, PlannedLine, RuleDraft, Tone as LineTone, WEEKDAYS, calendar_text, capability_lines, civil_when, demo_legacy_entries,
    draft_of_rule, history_by_version, limits_text, migration_report, migration_summary, mode_text, new_draft, next_departure,
    next_occurrences, reactivation_note, service_capability, spec_of, state_tag, tick_text, weekday_name, window_capability,
};
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::store::{AgentsStore, HarnessLink, View};
use inser_agents_ui::widgets::modal_focus::ModalFocus;
use inser_agents_ui::widgets::settings_ui::{
    Button, FieldSelect, SelectOption, Tone, WithFocus, action_error, add_row_focused, confirm, field, focusable, form_field, group, on_escape,
    pending, row, section, tag,
};
use inser_core::harness::ServiceSummary;
use inser_core::harness::schedule::{self as core, Action, Console, RegistryView, Rule, RuleState, RunMode, Snapshot, Weekday, Zone};
use inser_core::harness::service::{Mode, Owner};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::control::{Control, ControlStyle as _};
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

use super::super::harness::service::{can_start, host_line};
use crate::controls::segmented;
use crate::roles;

const HOUR_MS: i64 = 3_600_000;

#[derive(Clone, PartialEq, Eq, Hash)]
struct LocalScope {
    window: gpui_kit::WindowId,
    store: gpui_kit::EntityId,
    epoch: u64,
    profile: String,
}

impl LocalScope {
    fn new(window: gpui_kit::WindowId, store: &Entity<AgentsStore>, cx: &App) -> Self {
        let s = store.read(cx);
        Self { window, store: store.entity_id(), epoch: s.epoch, profile: s.draft_profile() }
    }
}

type DraftList = Rc<Vec<Rc<RuleDraft>>>;

/// Le panneau des réglages ne retient que les brouillons locaux validés. Chaque retour
/// recrée les contrôles, abonnements et droits à partir de la connexion du moment.
#[derive(Clone, Default)]
pub(crate) struct LocalRules(Rc<RefCell<HashMap<LocalScope, DraftList>>>);

impl LocalRules {
    fn read(&self, scope: &LocalScope) -> DraftList {
        self.0.borrow().get(scope).cloned().unwrap_or_default()
    }

    fn current(&self, scope: &LocalScope, shown: &DraftList) -> bool {
        self.0.borrow().get(scope).map_or_else(|| shown.is_empty(), |saved| Rc::ptr_eq(saved, shown))
    }
}

/// Ce qu'une confirmation attend.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pending {
    Activate { id: String, revision: u32 },
    Archive { id: String },
}

/// Le destinataire est choisi à l'ouverture. Une relecture du service ne transforme jamais
/// le geste « garder dans cette fenêtre » en une écriture dans un registre.
enum SaveTo {
    Window(Option<Rc<RuleDraft>>),
    Service((u64, bool, u64)),
    Console,
}

fn local_conflict() -> String {
    tr(
        "This local draft changed. Reopen it from the list before editing.",
        "Ce brouillon local a changé. Reprends-le dans la liste avant de le modifier.",
    ).into()
}

/// Le formulaire d'une version.
struct RuleForm {
    target: SaveTo,
    /// `Some((id, révision vue))` : modification.
    editing: Option<(String, u32)>,
    draft: RuleDraft,
    name: Entity<InputState>,
    id: Entity<InputState>,
    times: Entity<InputState>,
    project: Entity<InputState>,
    prompt: Entity<InputState>,
    per_day: Entity<InputState>,
    failures: Entity<InputState>,
    minutes: Entity<InputState>,
    cost: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl RuleForm {
    /// Le brouillon tel que saisi.
    fn current(&self, cx: &App) -> RuleDraft {
        let value = |input: &Entity<InputState>| input.read(cx).value().to_string();
        RuleDraft {
            name: value(&self.name),
            id: value(&self.id),
            times: value(&self.times),
            project: value(&self.project),
            prompt: value(&self.prompt),
            max_runs_per_day: value(&self.per_day),
            failure_threshold: value(&self.failures),
            max_minutes: value(&self.minutes),
            max_cost: value(&self.cost),
            ..self.draft.clone()
        }
    }
}

/// Le rythme de relecture du registre pendant que la page est ouverte.
const REFRESH: Duration = Duration::from_secs(10);

/// Le registre du service, tel que son propriétaire l'a rendu en dernier.
#[derive(Default)]
struct Service {
    view: Option<RegistryView>,
    /// La dernière relecture a échoué ; la vue gardée peut être ancienne.
    error: Option<String>,
    /// Le lien pour lequel `view` a été demandée : `(génération, écrit, connexion)`.
    link: Option<(u64, bool, u64)>,
    /// Numéro de la dernière demande : une réponse plus ancienne est ignorée.
    asked: u64,
    /// Un geste attend sa réponse : aucun autre ne part.
    busy: bool,
}

/// Le service vu de l'extérieur, quand cette fenêtre n'y est pas rattachée.
#[derive(Default)]
struct Outside {
    /// La page est à l'écran sans lien : l'état du service est suivi.
    followed: bool,
    summary: Option<Result<ServiceSummary, String>>,
    /// Numéro de la dernière lecture : une réponse plus ancienne est ignorée.
    asked: u64,
    /// Le démarrage demandé attend sa réponse.
    starting: bool,
}

/// La capacité d'après l'état du service, sans lien avec lui. `None` : profil lié à la fenêtre,
/// que [`window_capability`] décrit.
fn outside_lines(summary: &Result<ServiceSummary, String>) -> Option<CapabilityLines> {
    let stopped = || Some(core::Block::NoOwner.message());
    let summary = match summary {
        Ok(summary) => summary,
        Err(reason) => return Some(CapabilityLines { host: reason.clone(), admission: unread_admission(), block: stopped() }),
    };
    let (host, block) = match (&summary.view.mode, &summary.view.owner) {
        // Le service tourne et fait partir les règles, même si cette fenêtre ne l'a pas rejoint.
        (_, Owner::Running { .. }) => (host_line(summary).0, None),
        (Ok(Mode::Bound), Owner::Absent) => return None,
        (Err(reason), Owner::Absent) => (reason.clone(), stopped()),
        _ => (host_line(summary).0, stopped()),
    };
    Some(CapabilityLines { host, admission: unread_admission(), block })
}

fn unread_admission() -> String {
    tr("Checked once this window is attached to the running service.", "Vérifiée quand cette fenêtre est rattachée au service actif.").into()
}

/// Ce que le Kernel dit d'une copie séparée d'un projet, condition d'une règle Auto.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ProjectCopy {
    Reading,
    Possible,
    /// La règle partirait pour être refusée : la raison du départ, dite avant lui.
    Refused(String),
    /// La lecture a échoué ; rien n'est affirmé.
    Unknown(String),
}

impl ProjectCopy {
    fn line(&self) -> Option<(String, LineTone)> {
        match self {
            ProjectCopy::Possible => None,
            ProjectCopy::Reading => Some((tr("Checking that this project allows a separate copy…", "Vérification qu'une copie séparée du projet est possible…").into(), LineTone::Muted)),
            ProjectCopy::Refused(reason) => Some((tr_format!("This rule cannot run: {reason}", "Cette règle ne peut pas partir : {reason}"), LineTone::Error)),
            ProjectCopy::Unknown(reason) => Some((
                tr_format!("Could not check that this project allows a separate copy: {reason}", "Impossible de vérifier qu'une copie séparée du projet est possible : {reason}"),
                LineTone::Warn,
            )),
        }
    }
}

pub struct RulesPanel {
    store: Entity<AgentsStore>,
    service: Service,
    outside: Outside,
    /// Par projet, la dernière lecture (son numéro) pour les règles Auto enregistrées, testées ou
    /// en cours d'activation.
    copies: HashMap<String, (u64, ProjectCopy)>,
    /// Le créneau de l'historique dont la session n'a pas pu s'ouvrir, et pourquoi.
    unopened: Option<(String, String)>,
    _refresh: Task<()>,
    console: Option<Box<dyn Console>>,
    /// La recette visuelle a été demandée.
    demo: bool,
    console_error: Option<String>,
    form: Option<RuleForm>,
    /// Le clavier du formulaire ouvert, et le bouton « Nouvelle règle » qu'il remplace.
    keys: Option<ModalFocus>,
    add_focus: FocusHandle,
    confirming: Option<Pending>,
    /// Fiches dont l'historique ou la simulation est ouvert.
    history: HashSet<String>,
    simulated: HashSet<String>,
    /// Brouillons rédigés hors ligne (sans console) : gardés dans cette fenêtre seulement.
    local: DraftList,
    saved: Option<(LocalRules, LocalScope)>,
    message: Option<String>,
    error: Option<String>,
    _observed: Subscription,
}

fn tone_color(tone: LineTone, cx: &App) -> Rgba {
    let t = cx.tokens();
    match tone {
        LineTone::Error => t.diag_error,
        LineTone::Warn => t.diag_warning,
        LineTone::Ok => t.fg_soft,
        LineTone::Muted => t.fg_muted,
    }
}

fn small(text: impl Into<SharedString>, color: Rgba, cx: &App) -> gpui_kit::Div {
    div().text_role(typography::DESCRIPTION, cx).text_color(color).child(text.into())
}

impl RulesPanel {
    pub(super) fn with_local(store: Entity<AgentsStore>, saved: LocalRules, window: &Window, cx: &mut Context<Self>) -> Self {
        let mut panel = Self::new(store, cx);
        if !panel.demo {
            let scope = LocalScope::new(window.window_handle().window_id(), &panel.store, cx);
            panel.local = saved.read(&scope);
            panel.saved = Some((saved, scope));
        }
        panel
    }

    fn track_local(&mut self, cx: &App) {
        let Some((saved, scope)) = self.saved.as_mut() else { return };
        let current = LocalScope::new(scope.window, &self.store, cx);
        if *scope != current {
            *scope = current;
            self.local = saved.read(scope);
            self.form = None;
            self.confirming = None;
            self.message = None;
            self.error = None;
        }
    }

    /// Un geste tardif d'une ancienne page ne doit pas écraser la nouvelle liste.
    fn local_current(&self, cx: &App) -> bool {
        self.saved.as_ref().is_none_or(|(saved, scope)| {
            *scope == LocalScope::new(scope.window, &self.store, cx) && saved.current(scope, &self.local)
        })
    }

    pub fn new(store: Entity<AgentsStore>, cx: &mut Context<Self>) -> Self {
        let (console, console_error) = match core::demo_console() {
            Some(Ok(console)) => (Some(console), None),
            Some(Err(e)) => (None, Some(e)),
            None => (None, None),
        };
        Self::build(store, console, console_error, core::demo_requested(), cx)
    }

    /// Essais : une console fournie (moteur sur hôte de test et dossier temporaire).
    #[cfg(test)]
    fn with_console(store: Entity<AgentsStore>, console: Box<dyn Console>, cx: &mut Context<Self>) -> Self {
        Self::build(store, Some(console), None, true, cx)
    }

    fn build(store: Entity<AgentsStore>, console: Option<Box<dyn Console>>, console_error: Option<String>, demo: bool, cx: &mut Context<Self>) -> Self {
        let observed = cx.observe(&store, |this: &mut Self, _, cx| {
            this.track_local(cx);
            this.track_link(cx);
            this.track_outside(cx);
            cx.notify();
        });
        let refresh = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH).await;
                let Ok(()) = this.update(cx, |this, cx| {
                    if this.shown(cx) && this.service.link.is_some() && !this.service.busy {
                        this.exchange(None, cx);
                    } else if this.outside.followed && !this.outside.starting {
                        this.read_outside(cx);
                    }
                }) else { return };
            }
        });
        let mut panel = Self {
            _observed: observed,
            store,
            service: Service::default(),
            outside: Outside::default(),
            copies: HashMap::new(),
            unopened: None,
            _refresh: refresh,
            console,
            demo,
            console_error,
            form: None,
            keys: None,
            add_focus: cx.focus_handle(),
            confirming: None,
            history: HashSet::new(),
            simulated: HashSet::new(),
            local: DraftList::default(),
            saved: None,
            message: None,
            error: None,
        };
        panel.track_link(cx);
        panel.track_outside(cx);
        panel
    }

    fn shown(&self, cx: &App) -> bool {
        let store = self.store.read(cx);
        store.view == View::Settings && store.settings_page == SettingsPage::Named(NamedPage::Schedules)
    }

    fn service_link(&self, cx: &App) -> Option<(u64, bool, u64)> {
        let store = self.store.read(cx);
        store.service_link.filter(|_| !store.is_bash()).map(|l| (l.generation, l.writer && store.read_only_service().is_none(), store.epoch))
    }

    /// Un autre propriétaire, un autre rôle ou une nouvelle connexion : le registre est relu.
    fn track_link(&mut self, cx: &mut Context<Self>) {
        if self.demo {
            return;
        }
        let link = self.service_link(cx);
        if link == self.service.link {
            return;
        }
        // Un autre Kernel peut répondre autrement.
        self.copies.clear();
        // Une réponse en route pour l'ancien lien ne dira rien de celui-ci. Un geste sans réponse
        // reste signalé : son effet se lit dans le registre relu.
        if self.service.busy {
            self.error = Some(tr("The connection changed before the answer. Check the rule below.", "La connexion a changé avant la réponse. Vérifie la règle ci-dessous.").into());
        }
        let same_registry = self.service.link.zip(link).is_some_and(|((generation, _, epoch), (g, _, e))| (generation, epoch) == (g, e));
        let kept = self.service.view.take().filter(|_| same_registry);
        if !same_registry {
            self.confirming = None;
        }
        self.service = Service { view: kept, link, asked: self.service.asked + 1, ..Service::default() };
        if link.is_some() {
            self.exchange(None, cx);
        }
    }

    /// Une règle Auto exige une copie séparée : demandé au Kernel dès maintenant, pas à l'échéance.
    fn check_copy(&mut self, destination: &core::Destination, cx: &mut Context<Self>) {
        if destination.mode != RunMode::Auto || self.demo {
            return;
        }
        let Some(backend) = super::super::harness::core_of(cx) else { return };
        let project = destination.project.clone();
        let asked = self.ask_copy(&project);
        let read = backend.runtime().spawn(inser_core::harness::harness_rule_refusal(&backend.harness, project.clone()));
        cx.spawn(async move |this, cx| {
            let answer = read.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| this.copy_answered(&project, asked, answer, cx));
        })
        .detach();
        cx.notify();
    }

    fn ask_copy(&mut self, project: &str) -> u64 {
        let asked = self.copies.get(project).map_or(1, |(asked, _)| asked + 1);
        self.copies.insert(project.to_owned(), (asked, ProjectCopy::Reading));
        asked
    }

    /// Un refus ferme la confirmation ouverte : activer cette règle ne ferait partir que des refus.
    fn copy_answered(&mut self, project: &str, asked: u64, answer: Result<Option<String>, String>, cx: &mut Context<Self>) {
        // Une réponse plus ancienne que la dernière demande est ignorée.
        let Some((_, copy)) = self.copies.get_mut(project).filter(|(latest, _)| *latest == asked) else { return };
        *copy = match answer {
            Ok(None) => ProjectCopy::Possible,
            Ok(Some(reason)) => ProjectCopy::Refused(reason),
            Err(reason) => ProjectCopy::Unknown(reason),
        };
        if matches!(copy, ProjectCopy::Refused(_))
            && let Some(Pending::Activate { id, revision }) = self.confirming.clone()
            && let Some(rule) = self.registry().and_then(|s| s.rules.into_iter().find(|r| r.id == id))
            && rule.version(revision).is_some_and(|v| v.spec.destination.mode == RunMode::Auto && v.spec.destination.project == project)
        {
            self.confirming = None;
        }
        cx.notify();
    }

    /// Ce qu'il faut dire d'une règle envoyée vers `destination`.
    fn copy_of(&self, destination: &core::Destination) -> Option<&ProjectCopy> {
        self.copies.get(&destination.project).filter(|_| destination.mode == RunMode::Auto).map(|(_, copy)| copy)
    }

    /// Ouvre la session d'une exécution, ou dit pourquoi elle manque, sous sa ligne.
    fn open_run(&mut self, key: &str, session: &str, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let why = if store.tasks.contains_key(session) {
            None
        } else if store.link == HarnessLink::Ready {
            Some(tr(
                "This session was deleted. The rule keeps its result here.",
                "Cette session a été supprimée. La règle garde ici son résultat.",
            ))
        } else {
            Some(tr("The harness is not connected: its sessions cannot be opened yet.", "Le harness n'est pas connecté : ses sessions ne s'ouvrent pas encore."))
        };
        self.unopened = why.map(|why| (key.to_owned(), why.to_owned()));
        if self.unopened.is_none() {
            self.store.update(cx, |s, cx| s.open_session(session, false, cx));
        }
        cx.notify();
    }

    fn history_line(&self, line: HistoryLine, index: String, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let text = format!("{} · {}", line.when, line.text);
        let color = tone_color(line.tone, cx);
        let id = SharedString::from(format!("rule-log-{index}"));
        let place = |d: gpui_kit::Stateful<gpui_kit::Div>| d.px(px(6.0)).py(px(1.0)).rounded(px(5.0));
        let Some(session) = line.session else {
            return place(div().id(id)).test_support().role(gpui_kit::Role::Label).aria_label(SharedString::from(text.clone())).child(small(text, color, cx)).into_any_element();
        };
        let why = self.unopened.as_ref().filter(|(key, _)| *key == line.key).map(|(_, why)| why.clone());
        let label = SharedString::from(tr_format!("Open the session · {text}", "Ouvrir la session · {text}"));
        let open = cx.listener(move |this, _, _, cx| this.open_run(&line.key, &session, cx));
        div()
            .child(WithFocus::new(id.clone(), move |focus, _, cx| {
                place(focusable(div().id(id), &focus, true, cx))
                    .test_support()
                    .role(gpui_kit::Role::Button)
                    .aria_label(label)
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.group_hover))
                    .on_click(open)
                    .child(small(text, color, cx).min_w_0())
                    .child(div().flex_none().text_color(t.fg_faint).child(Icon::new(Lucide::ArrowUpRight).with_size(px(12.0))))
                    .into_any_element()
            }))
            .children(why.map(|why| {
                small(why.clone(), t.diag_warning, cx).id(SharedString::from(format!("rule-log-missing-{index}"))).test_support().role(gpui_kit::Role::Status).aria_label(SharedString::from(why)).px(px(6.0))
            }))
            .into_any_element()
    }

    /// Sans lien, la page à l'écran suit l'état du service.
    fn track_outside(&mut self, cx: &mut Context<Self>) {
        let followed = !self.demo && !self.store.read(cx).is_bash() && self.service.link.is_none() && self.shown(cx);
        if followed && !self.outside.followed {
            self.read_outside(cx);
        }
        self.outside.followed = followed;
    }

    /// Lit l'état du service sans rien lancer.
    fn read_outside(&mut self, cx: &mut Context<Self>) {
        if self.store.read(cx).is_bash() {
            return;
        }
        let Some(backend) = super::super::harness::core_of(cx) else { return };
        self.outside.asked += 1;
        let asked = self.outside.asked;
        let read = backend.runtime().spawn({
            let backend = backend.clone();
            async move { inser_core::harness::harness_service_summary(&backend.harness).await }
        });
        cx.spawn(async move |this, cx| {
            let summary = read.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                if asked == this.outside.asked {
                    this.outside.summary = Some(summary);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// « Démarrer » : le même départ que dans Réglages › Application, puis la fenêtre le rejoint.
    fn start_service(&mut self, cx: &mut Context<Self>) {
        if self.store.read(cx).is_bash() {
            return;
        }
        let Some(backend) = super::super::harness::core_of(cx).filter(|_| !self.outside.starting) else { return };
        self.outside.starting = true;
        self.error = None;
        let start = backend.runtime().spawn({
            let backend = backend.clone();
            async move { inser_core::harness::harness_service_start(&backend.harness).await }
        });
        cx.spawn(async move |this, cx| {
            let started = start.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.outside.starting = false;
                match started {
                    Ok(_) => inser_agents::harness::diagnostic::HarnessDiagnosticModel::retry(cx),
                    Err(e) => this.error = Some(tr_format!("Could not start the service: {e}", "Démarrage du service impossible : {e}")),
                }
                this.read_outside(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Relit le registre du service, après un geste s'il y en a un.
    fn exchange(&mut self, gesture: Option<(Action, String)>, cx: &mut Context<Self>) {
        let Some(backend) = super::super::harness::core_of(cx) else { return };
        self.service.asked += 1;
        self.service.busy = gesture.is_some();
        let asked = self.service.asked;
        let (action, done) = gesture.map_or((None, None), |(a, d)| (Some(a), Some(d)));
        let answer = backend.runtime().spawn(inser_core::harness::harness_rules(&backend.harness, action));
        cx.spawn(async move |this, cx| {
            let answer = answer.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| this.receive(asked, answer, done, cx));
        })
        .detach();
        cx.notify();
    }

    /// La réponse du service. `done` : le message d'un geste réussi.
    fn receive(&mut self, asked: u64, answer: Result<Option<RegistryView>, String>, done: Option<String>, cx: &mut Context<Self>) {
        if asked != self.service.asked {
            return;
        }
        self.service.busy = false;
        match answer {
            Ok(view) => {
                let offered = view.is_some();
                self.service.view = view;
                self.service.error = None;
                if done.is_some() {
                    self.error = (!offered).then(core::no_upstream_guarantee);
                    if offered {
                        self.message = done;
                        if self.form.as_ref().is_some_and(|f| matches!(f.target, SaveTo::Service(_))) {
                            self.form = None;
                        }
                    }
                }
            }
            // Le formulaire et la règle restent : rien n'a été enregistré, ou l'effet se relit.
            Err(e) if done.is_some() => self.error = Some(e),
            Err(e) => self.service.error = Some(e),
        }
        cx.notify();
    }

    fn registry(&self) -> Option<Snapshot> {
        match &self.console {
            Some(console) => Some(console.snapshot()),
            None => self.service.view.as_ref().map(|v| v.registry.clone()),
        }
    }

    /// Une page qui peut changer les règles : le double, ou le service dont cette fenêtre écrit le profil.
    fn writes(&self) -> bool {
        self.console.is_some() || self.service.view.is_none() || self.service.link.is_some_and(|(_, writes, _)| writes)
    }

    /// La recette visuelle est-elle active ? Alors l'ancien transport n'est jamais sollicité.
    pub fn is_demo(&self) -> bool {
        self.demo
    }

    fn now_ms(&self) -> i64 {
        self.console.as_ref().map_or_else(inser_agents::now_ms, |c| c.now_ms())
    }

    fn capability(&self, cx: &App) -> CapabilityLines {
        match &self.console {
            Some(console) => {
                let cap = console.capability();
                capability_lines(&cap, &cap.profile.clone(), true)
            }
            None if self.store.read(cx).is_bash() => CapabilityLines {
                host: tr("Bash has no background scheduling service.", "Bash ne propose pas de service de planification en arrière-plan.").into(),
                admission: tr(
                    "Only the Kernel background service can admit scheduled runs.",
                    "Seul le service en arrière-plan du Kernel peut admettre les exécutions programmées.",
                ).into(),
                block: Some(tr(
                    "In Bash you can draft rules and preview their dates in this window only.",
                    "Avec Bash, tu peux rédiger des règles et simuler leurs dates dans cette fenêtre seulement.",
                ).into()),
            },
            None if self.service.view.is_some() => {
                let view = self.service.view.as_ref().expect("vue lue ci-dessus");
                service_capability(&view.capability, self.writes())
            }
            None => {
                let link = self.store.read(cx).service_link;
                let outside = self.outside.summary.as_ref().filter(|_| link.is_none()).and_then(outside_lines);
                outside.unwrap_or_else(|| {
                    let cap = window_capability(link.as_ref());
                    let mut lines = capability_lines(&cap, &cap.profile.clone(), false);
                    if link.is_none() {
                        lines.admission = unread_admission();
                    }
                    lines
                })
            }
        }
    }

    fn act(&mut self, cx: &mut Context<Self>, action: Action, done: String) {
        let Some(console) = self.console.as_mut() else {
            if self.service.view.is_some() {
                if !self.service.busy {
                    self.confirming = None;
                    self.exchange(Some((action, done)), cx);
                }
                return;
            }
            self.error = Some(core::no_upstream_guarantee());
            cx.notify();
            return;
        };
        match action.apply(console.as_mut()) {
            Ok(_) => {
                self.error = None;
                self.message = Some(done);
            }
            Err(e) => self.error = Some(e),
        }
        self.confirming = None;
        cx.notify();
    }

    fn form_busy(&self) -> bool {
        self.form.is_some() || self.confirming.is_some() || self.service.busy
    }

    fn open_form(&mut self, rule: Option<&Rule>, window: &mut Window, cx: &mut Context<Self>) {
        if self.form_busy() || !self.writes() {
            return;
        }
        let target = if self.console.is_some() {
            SaveTo::Console
        } else if self.service.view.is_some() {
            let Some(link) = self.service.link else { return };
            SaveTo::Service(link)
        } else if rule.is_none() {
            SaveTo::Window(None)
        } else {
            return;
        };
        let s = self.store.read(cx);
        let engine = offered_engines(&s.engines).first().map(|e| e.id.clone()).unwrap_or_else(|| "claude".into());
        let project = s.known_repos(cx).into_iter().next().map(|r| r.path).unwrap_or_default();
        let draft = rule.map_or_else(|| new_draft(&engine, &project), draft_of_rule);
        let editing = rule.and_then(|r| Some((r.id.clone(), r.latest()?.revision)));
        self.edit_form(draft, target, editing, window, cx);
    }

    fn resume_local(&mut self, original: &Rc<RuleDraft>, window: &mut Window, cx: &mut Context<Self>) {
        if self.form_busy() {
            return;
        }
        if !self.local_current(cx) || !self.local.iter().any(|d| Rc::ptr_eq(d, original)) {
            self.error = Some(local_conflict());
            cx.notify();
            return;
        }
        self.edit_form((**original).clone(), SaveTo::Window(Some(original.clone())), None, window, cx);
    }

    fn edit_form(&mut self, draft: RuleDraft, target: SaveTo, editing: Option<(String, u32)>, window: &mut Window, cx: &mut Context<Self>) {
        let input = |value: &str, placeholder: &str, window: &mut Window, cx: &mut Context<Self>| {
            let (value, placeholder) = (value.to_string(), placeholder.to_string());
            cx.new(|cx| {
                let mut s = InputState::new(window, cx).placeholder(placeholder);
                s.set_value(value, window, cx);
                s
            })
        };
        let name = input(&draft.name, tr("Nightly check", "Vérification nocturne"), window, cx);
        let id = input(&draft.id, "verif-nocturne", window, cx);
        let times = input(&draft.times, "02:30, 14:00", window, cx);
        let project = input(&draft.project, "/chemin/du/projet", window, cx);
        let prompt = input(&draft.prompt, tr("What should the run do?", "Que doit faire l'exécution ?"), window, cx);
        let per_day = input(&draft.max_runs_per_day, "", window, cx);
        let failures = input(&draft.failure_threshold, "", window, cx);
        let minutes = input(&draft.max_minutes, "", window, cx);
        let cost = input(&draft.max_cost, tr("none", "aucun"), window, cx);
        let notify = |_: &mut Self, _: Entity<InputState>, ev: &InputEvent, cx: &mut Context<Self>| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        };
        let subscriptions = [&name, &id, &times, &project, &prompt, &per_day, &failures, &minutes, &cost]
            .into_iter()
            .map(|input| cx.subscribe(input, notify))
            .collect();
        self.keys = Some(ModalFocus::new(window, cx));
        window.focus(&name.focus_handle(cx), cx);
        self.form = Some(RuleForm {
            target,
            editing,
            draft,
            name,
            id,
            times,
            project,
            prompt,
            per_day,
            failures,
            minutes,
            cost,
            _subscriptions: subscriptions,
        });
        self.message = None;
        self.error = None;
        cx.notify();
    }

    /// Recette visuelle : avance l'horloge contrôlée du double et montre le bilan des réveils.
    fn advance(&mut self, ms: i64, cx: &mut Context<Self>) {
        if let Some(tick) = self.console.as_mut().and_then(|c| c.advance(ms)) {
            self.message = Some(tick_text(&tick));
        }
        cx.notify();
    }

    fn close_form(&mut self, cx: &mut Context<Self>) {
        self.form = None;
        self.error = None;
        cx.notify();
    }

    fn patch(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut RuleDraft)) {
        if let Some(form) = self.form.as_mut() {
            f(&mut form.draft);
        }
        cx.notify();
    }

    /// La simulation et le geste final vérifient la même destination et le même identifiant.
    fn validate_form(&self, form: &RuleForm, draft: &RuleDraft, cx: &App) -> Result<(core::Spec, Option<usize>), String> {
        let id = draft.id.trim();
        if !core::valid_id(id) {
            return Err(tr(
                "Use a–z, 0–9 and hyphens for the rule ID, starting with a letter, 40 characters at most.",
                "L'identifiant de règle utilise a-z, 0-9 et -, commence par une lettre, 40 caractères au plus.",
            ).into());
        }
        let mut replace = None;
        match &form.target {
            SaveTo::Window(original) => {
                if !self.local_current(cx) {
                    return Err(local_conflict());
                }
                if let Some(original) = original {
                    // Une ligne remplacée, même avec le même nom et le même identifiant, n'est plus celle qui a été ouverte.
                    replace = Some(self.local.iter().position(|d| Rc::ptr_eq(d, original) && d.id == id).ok_or_else(local_conflict)?);
                }
                if self.local.iter().enumerate().any(|(i, d)| Some(i) != replace && d.id.trim() == id) {
                    return Err(tr_format!(
                        "A local draft already uses {id}. Choose another ID or cancel and reopen that draft.",
                        "Un brouillon local utilise déjà {id}. Choisis un autre identifiant ou annule et reprends ce brouillon."
                    ));
                }
            }
            SaveTo::Service(link) if self.service.link != Some(*link) || self.service_link(cx) != Some(*link)
                || !link.1 || self.service.view.as_ref().is_none_or(|v| v.capability.generation != Some(link.0)) => {
                return Err(tr(
                    "The service connection changed. Nothing was sent. Check the registry before starting again.",
                    "La connexion au service a changé. Rien n'a été envoyé. Vérifie le registre avant de recommencer.",
                ).into());
            }
            SaveTo::Service(_) | SaveTo::Console => {}
        }
        Ok((spec_of(draft)?, replace))
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.form.as_ref().filter(|_| !self.service.busy) else { return };
        let mut draft = form.current(cx);
        let (spec, replace) = match self.validate_form(form, &draft, cx) {
            Ok(valid) => valid,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        if matches!(form.target, SaveTo::Window(_)) {
            draft.id = draft.id.trim().to_owned();
            let local = Rc::make_mut(&mut self.local);
            if let Some(index) = replace {
                local[index] = Rc::new(draft);
            } else {
                local.push(Rc::new(draft));
            }
            if let Some((saved, scope)) = &self.saved {
                saved.0.borrow_mut().insert(scope.clone(), self.local.clone());
            }
            self.message = Some(
                tr(
                    "Draft kept in this window only. Nothing was sent or scheduled.",
                    "Brouillon gardé dans cette fenêtre seulement. Rien n'a été envoyé ni programmé.",
                )
                .into(),
            );
            self.close_form(cx);
            return;
        }
        let editing = form.editing.clone();
        self.check_copy(&spec.destination, cx);
        let id = draft.id.trim().to_string();
        let done = match &editing {
            Some(_) => tr_format!("{id}: new version saved. Its state is unchanged.", "{id} : nouvelle version enregistrée, état inchangé."),
            None => tr_format!("{id}: draft created. Nothing runs until you enable it.", "{id} : brouillon créé, rien ne part avant ton activation."),
        };
        self.error = None;
        let action = match editing {
            Some((id, expected_revision)) => Action::Edit { id, expected_revision, spec },
            None => Action::Create { id, spec },
        };
        self.act(cx, action, done);
        // Chez le service, le formulaire se ferme avec la réponse ([`Self::receive`]).
        if self.console.is_some() && self.error.is_none() {
            self.form = None;
        }
    }

    fn capability_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let lines = self.capability(cx);
        let starting = self.outside.starting;
        let show_start = !self.store.read(cx).is_bash()
            && (starting || self.service.link.is_none() && matches!(&self.outside.summary, Some(Ok(s)) if can_start(s)));
        let start = show_start.then(|| {
            Button::new("rules-service-start")
                .disabled(starting)
                .name(tr("Start the background service", "Démarrer le service en arrière-plan"))
                .label(if starting { tr("Starting…", "Démarrage…") } else { tr("Start", "Démarrer") })
                .on_click(cx.listener(|this, _, _, cx| this.start_service(cx)))
        });
        let mut rows = vec![
            row()
                .child(
                    div()
                        .id("rules-host")
                        .test_support()
                        .role(gpui_kit::Role::Status)
                        .aria_label(SharedString::from(lines.host.clone()))
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(div().text_color(t.fg).child(tr("Host", "Hôte")))
                        .child(small(lines.host, t.fg_muted, cx)),
                )
                .when_some(start, |d, start| d.child(div().flex_none().child(start)))
                .into_any_element(),
            row()
                .child(
                    div()
                        .id("rules-admission")
                        .test_support()
                        .role(gpui_kit::Role::Status)
                        .aria_label(SharedString::from(lines.admission.clone()))
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(div().text_color(t.fg).child(tr("Admission guarantee", "Garantie d'admission")))
                        .child(small(lines.admission, if lines.block.is_some() { t.diag_warning } else { t.fg_muted }, cx)),
                )
                .into_any_element(),
        ];
        if let Some(block) = lines.block {
            let line = tr_format!("Nothing will start: {block}", "Rien ne partira : {block}");
            rows.push(
                row()
                    .child(
                        small(line.clone(), t.diag_warning, cx)
                            .id("rules-blocked")
                            .test_support()
                            .role(gpui_kit::Role::Status)
                            .aria_label(SharedString::from(line))
                            .min_w_0()
                            .flex_1(),
                    )
                    .into_any_element(),
            );
        }
        rows.push(row().child(small(core::seasonal_rules(), t.fg_muted, cx).min_w_0().flex_1()).into_any_element());
        if self.demo {
            let now = self.now_ms();
            let zone = Zone::parse(inser_agents::settings::schedules::rules::DEFAULT_ZONE).ok();
            let clock = zone.map(|z| civil_when(&z.civil_of(now).format("%Y%m%dT%H%M").to_string())).unwrap_or_default();
            rows.push(
                row()
                    .child(small(tr_format!("Simulated clock (test double): {clock}, Europe/Paris", "Horloge simulée (double de test) : {clock}, Europe/Paris"), t.fg_muted, cx).flex_1())
                    .child(Button::new("rules-advance-hour").tone(Tone::Ghost).label(tr("+1 hour", "+1 heure")).on_click(cx.listener(|this, _, _, cx| this.advance(HOUR_MS, cx))))
                    .child(
                        Button::new("rules-advance-day").tone(Tone::Ghost).label(tr("+1 day", "+1 jour")).on_click(cx.listener(|this, _, _, cx| this.advance(24 * HOUR_MS, cx))),
                    )
                    .into_any_element(),
            );
        }
        group(rows, cx).into_any_element()
    }

    fn occurrences_view(&self, id: &str, lines: &[PlannedLine], cx: &App) -> AnyElement {
        let t = *cx.tokens();
        div()
            .id(SharedString::from(format!("rule-next-{id}")))
            .mt(px(4.0))
            .flex()
            .flex_col()
            .gap(px(1.0))
            .child(small(tr("Next 3 occurrences (offline simulation)", "3 prochaines occurrences (simulation hors ligne)"), t.fg_soft, cx))
            .children(lines.iter().enumerate().map(|(index, l)| {
                let text = match &l.note {
                    Some(note) => format!("{} · {note}", l.when),
                    None => l.when.clone(),
                };
                div()
                    .id(SharedString::from(format!("rule-occurrence-{id}-{index}")))
                    .role(gpui_kit::Role::Label)
                    .aria_label(SharedString::from(text.clone()))
                    .child(small(text, if l.note.is_some() { t.diag_warning } else { t.fg_muted }, cx))
            }))
            .into_any_element()
    }

    fn rule_view(&self, rule: &Rule, occurrences: &[core::Occurrence], cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let Some(version) = rule.latest().cloned() else { return div().into_any_element() };
        let spec = &version.spec;
        let now = self.now_ms();
        let id = rule.id.clone();
        let (state_tone, state) = state_tag(rule);
        let departure = next_departure(rule, now);
        let applied = match rule.state {
            RuleState::Active { revision, .. } => rule.version(revision).map_or(spec.clone(), |v| v.spec.clone()),
            _ => spec.clone(),
        };
        let service_limits = self.console.as_ref().map(|c| c.limits()).or(self.service.view.as_ref().map(|v| v.limits)).unwrap_or_default();
        let limits = service_limits.apply(&applied.limits);
        let archived = matches!(rule.state, RuleState::Archived { .. });
        let active = matches!(rule.state, RuleState::Active { .. });
        let engine = self.store.read(cx).engines.iter().find(|e| e.id == spec.destination.engine).map_or(spec.destination.engine.clone(), |e| e.name.clone());
        let what = format!("{} · {engine} · {}", repo_name(&spec.destination.project), mode_text(spec.destination.mode));
        let show_history = self.history.contains(&id);
        let show_simulation = self.simulated.contains(&id);
        let revision = version.revision;
        let (activate_id, pause_id, archive_id, history_id, simulate_id) = (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
        let edit_rule = rule.clone();
        let (test_destination, enable_destination) = (spec.destination.clone(), spec.destination.clone());
        let busy = self.form_busy() || !self.writes();
        let mut body = div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_baseline()
                    .gap_x(px(8.0))
                    .child(div().text_color(if active { t.fg } else { t.fg_muted }).child(spec.name.clone()))
                    .child(tag(state, cx).text_color(tone_color(state_tone, cx)))
                    .child(div().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_faint).child(format!("{id} · v{revision}"))),
            )
            .child(small(format!("{} · {}", calendar_text(&spec.calendar), spec.zone), t.fg_soft, cx))
            .child(small(what, t.fg_muted, cx))
            .child(small(tr_format!("“{}”", "« {} »", inser_agents::settings::schedules::short_prompt(&spec.destination.prompt, 90)), t.fg_soft, cx))
            .child(small(limits_text(&limits), t.fg_muted, cx))
            .child(
                div()
                    .id(SharedString::from(format!("rule-departure-{id}")))
                    .mt(px(4.0))
                    .role(gpui_kit::Role::Status)
                    .aria_label(SharedString::from(departure.text.clone()))
                    .child(small(departure.text, tone_color(departure.tone, cx), cx))
                    .children(departure.notes.into_iter().map(|n| small(n, t.fg_faint, cx))),
            );
        let copy = self.copy_of(&spec.destination);
        let checking = copy == Some(&ProjectCopy::Reading);
        if let Some((line, tone)) = copy.filter(|_| !archived).and_then(ProjectCopy::line) {
            body = body.child(
                small(line.clone(), tone_color(tone, cx), cx)
                    .id(SharedString::from(format!("rule-copy-{id}")))
                    .test_support()
                    .role(gpui_kit::Role::Status)
                    .aria_label(SharedString::from(line)),
            );
        }
        if show_simulation {
            body = match next_occurrences(spec, now, 3) {
                Ok(lines) => body.child(self.occurrences_view(&id, &lines, cx)),
                Err(error) => body.child(small(error, t.diag_error, cx)),
            };
        }
        if show_history {
            let history = history_by_version(rule, occurrences);
            let versions: Vec<AnyElement> = history
                .into_iter()
                .enumerate()
                .map(|(rev, v)| {
                    let none = v.lines.is_empty();
                    let lines: Vec<AnyElement> =
                        v.lines.into_iter().take(20).enumerate().map(|(i, l)| self.history_line(l, format!("{id}-{rev}-{i}"), cx)).collect();
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(small(format!("{} · {}", v.origin, v.calendar), t.fg_soft, cx).px(px(6.0)))
                        .when(none, |d| d.child(small(tr("No occurrence for this version.", "Aucune occurrence pour cette version."), t.fg_faint, cx).px(px(6.0))))
                        .children(lines)
                        .into_any_element()
                })
                .collect();
            body = body.child(div().id(SharedString::from(format!("rule-history-{id}"))).mt(px(6.0)).flex().flex_col().gap(px(4.0)).children(versions));
        }
        let actions = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(
                Button::new(SharedString::from(format!("rule-test-{id}")))
                    .tone(Tone::Ghost)
                    .label(if show_simulation { tr("Hide test", "Masquer l'essai") } else { tr("Test", "Tester") })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.simulated.remove(&simulate_id) {
                            this.simulated.insert(simulate_id.clone());
                            this.check_copy(&test_destination, cx);
                        }
                        cx.notify();
                    })),
            )
            .when(!archived && !active, |d| {
                d.child(Button::new(SharedString::from(format!("rule-enable-{id}"))).tone(Tone::Raised).label(tr("Enable…", "Activer…")).disabled(busy).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.confirming = Some(Pending::Activate { id: activate_id.clone(), revision });
                        this.check_copy(&enable_destination, cx);
                        cx.notify();
                    }),
                ))
            })
            .when(active, |d| {
                d.child(Button::new(SharedString::from(format!("rule-pause-{id}"))).tone(Tone::Default).label(tr("Pause", "Suspendre")).disabled(busy).on_click(
                    cx.listener(move |this, _, _, cx| {
                        let id = pause_id.clone();
                        let done = tr_format!("{id} paused.", "{id} suspendue.");
                        this.act(cx, Action::Pause { id }, done);
                    }),
                ))
            })
            .when(!archived, |d| {
                d.child(Button::new(SharedString::from(format!("rule-edit-{id}"))).tone(Tone::Ghost).label(tr("Edit", "Modifier")).disabled(busy).on_click(
                    cx.listener(move |this, _, window, cx| this.open_form(Some(&edit_rule), window, cx)),
                ))
                .child(Button::new(SharedString::from(format!("rule-archive-{id}"))).tone(Tone::Ghost).label(tr("Archive…", "Archiver…")).disabled(busy).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.confirming = Some(Pending::Archive { id: archive_id.clone() });
                        cx.notify();
                    }),
                ))
            })
            .child(
                Button::new(SharedString::from(format!("rule-history-toggle-{id}")))
                    .tone(Tone::Ghost)
                    .label(if show_history { tr("Hide history", "Masquer l'historique") } else { tr("History", "Historique") })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.history.remove(&history_id) {
                            this.history.insert(history_id.clone());
                        }
                        cx.notify();
                    })),
            );
        let confirmation = self.confirming.clone().filter(|p| match p {
            Pending::Activate { id: p, .. } | Pending::Archive { id: p } => *p == id,
        });
        let cancel = cx.entity().downgrade();
        div()
            .child(div().px(px(14.0)).py(px(12.0)).flex().flex_col().gap(px(8.0)).child(body).child(actions))
            .when_some(confirmation, |d, pending| {
                let waits = checking && matches!(pending, Pending::Activate { .. });
                let check = reactivation_note(rule).map(|n| format!(" {n}")).unwrap_or_default();
                let (message, action) = match &pending {
                    Pending::Activate { revision, .. } => (
                        tr_format!(
                            "Enable version {revision} of {id}? Only slots after now run; missed ones are never caught up. {}{check}",
                            "Activer la version {revision} de {id} ? Seuls les créneaux à venir partent ; les manqués ne sont jamais rattrapés. {}{check}",
                            core::seasonal_rules()
                        ),
                        tr("Enable", "Activer"),
                    ),
                    Pending::Archive { .. } => (
                        tr_format!(
                            "Archive {id}? It will never run again. Its versions and history are kept.",
                            "Archiver {id} ? Elle ne partira plus jamais. Ses versions et son historique sont gardés."
                        ),
                        tr("Archive", "Archiver"),
                    ),
                };
                d.child(confirm(
                    &format!("rule-{id}"),
                    message,
                    action,
                    waits,
                    None,
                    move |_, cx| {
                        cancel
                            .update(cx, |this, cx| {
                                this.confirming = None;
                                cx.notify();
                            })
                            .ok();
                    },
                    cx.listener(move |this, _, _, cx| match pending.clone() {
                        Pending::Activate { id, revision } => {
                            let done = tr_format!("{id} enabled from now on.", "{id} activée à partir de maintenant.");
                            this.act(cx, Action::Activate { id, seen_revision: revision }, done);
                        }
                        Pending::Archive { id } => {
                            let done = tr_format!("{id} archived. History kept.", "{id} archivée, historique gardé.");
                            this.act(cx, Action::Archive { id }, done);
                        }
                    }),
                    cx,
                ))
            })
            .into_any_element()
    }

    fn form_view(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let Some(f) = self.form.as_ref() else { return div().into_any_element() };
        let d = f.current(cx);
        let local = matches!(f.target, SaveTo::Window(_));
        let resumed = matches!(f.target, SaveTo::Window(Some(_)));
        let is_new = f.editing.is_none() && !resumed;
        let preview = self.validate_form(f, &d, cx).and_then(|(spec, _)| next_occurrences(&spec, self.now_ms(), 3));
        let input = |e: &Entity<InputState>, cx: &App| field(e, window, cx);
        let zones: Vec<SelectOption> = Zone::supported().map(|z| SelectOption::new(z, z)).collect();
        let this = cx.entity().downgrade();
        let zone = FieldSelect::new("rule-form-zone", zones, Some(d.zone.clone().into()), move |value, _, cx| {
            let value = value.to_string();
            this.update(cx, |this, cx| this.patch(cx, |d| d.zone = value)).ok();
        })
        .width(px(220.0));
        let offered: Vec<SelectOption> = offered_engines(&self.store.read(cx).engines).iter().map(|e| SelectOption::new(e.id.clone(), e.name.clone())).collect();
        let mut engines = offered;
        if !engines.iter().any(|o| o.value.as_ref() == d.engine) {
            engines.insert(0, SelectOption::new(d.engine.clone(), d.engine.clone()));
        }
        let this = cx.entity().downgrade();
        let engine = FieldSelect::new("rule-form-engine", engines, Some(d.engine.clone().into()), move |value, _, cx| {
            let value = value.to_string();
            this.update(cx, |this, cx| this.patch(cx, |d| d.engine = value)).ok();
        })
        .width(px(220.0));
        let this = cx.entity().downgrade();
        let mode = segmented(
            "rule-form-mode",
            &d.mode,
            vec![(RunMode::Plan, tr("Plan", "Plan").into()), (RunMode::Auto, "Auto".into())],
            move |mode, _, cx| {
                this.update(cx, |this, cx| this.patch(cx, |d| d.mode = mode)).ok();
            },
            cx,
        );
        let days = div().flex().items_center().gap(px(4.0)).children(WEEKDAYS.into_iter().map(|day: Weekday| {
            let on = d.days.contains(&day);
            let click = cx.listener(move |this, _, _, cx| {
                this.patch(cx, |d| {
                    if d.days.contains(&day) {
                        d.days.retain(|x| *x != day);
                    } else {
                        d.days.push(day);
                        d.days.sort();
                    }
                })
            });
            let day_id = SharedString::from(format!("rule-day-{day:?}"));
            WithFocus::new(day_id.clone(), move |focus, _, cx| {
                focusable(div().id(day_id), &focus, true, cx)
                    .role(gpui_kit::Role::Button)
                    .aria_label(weekday_name(day))
                    .aria_toggled(if on { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                    .flex()
                    .control(Control::LG, (26.0, 6.0), cx)
                    .px(px(6.0))
                    .items_center()
                    .justify_center()
                    .text_role(typography::BUTTON_SM, cx)
                    .cursor_pointer()
                    .when(on, |d| d.bg(t.fills().selected).text_color(t.fg))
                    .when(!on, |d| d.bg(t.fills().field).text_color(t.fg_faint))
                    .on_click(click)
                    .child(weekday_name(day).chars().take(3).collect::<String>())
                    .into_any_element()
            })
        }));
        let preview_view = match &preview {
            Ok(lines) => self.occurrences_view("form", lines, cx),
            Err(e) => small(e.clone(), t.diag_warning, cx).id("rule-form-invalid").test_support().role(gpui_kit::Role::Alert)
                .aria_label(SharedString::from(e.clone())).into_any_element(),
        };
        let hint = |text: &str| small(text.to_string(), t.fg_faint, cx).into_any_element();
        let ready = preview.is_ok() && !self.service.busy;
        let esc = cx.entity().downgrade();
        div()
            .id("rule-form")
            .key_context("AgentsSettingsEditor")
            .when_some(self.keys.as_ref(), |d, keys| d.track_focus(keys.card()))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(12.0))
            .on_key_down(on_escape(move |_, cx| {
                esc.update(cx, |this, cx| this.close_form(cx)).ok();
            }))
            .when(local, |d| d.child(small(
                tr(
                    "This local draft is lost if you close the window or switch profiles or hosts.",
                    "Ce brouillon local disparaît si tu fermes la fenêtre ou changes de profil ou d’hôte.",
                ), t.fg_muted, cx,
            )))
            .when(is_new && matches!(f.target, SaveTo::Service(_)), |d| d.child(small(
                tr(
                    "The Kernel service will keep this draft. It will only run once you enable it.",
                    "Le service du Kernel conservera ce brouillon. Rien ne partira avant que tu actives la règle.",
                ), t.fg_muted, cx,
            )))
            .child(form_field(tr("Name", "Nom"), None, false, input(&f.name, cx).w_full().id("rule-form-name").test_support(), cx))
            .child(form_field(
                tr("ID", "Identifiant"),
                Some(hint(if is_new {
                    tr("a–z, 0–9 and hyphens, a letter first. Up to 40 characters. It never changes.", "a-z, 0-9 et -, une lettre d'abord. 40 caractères au plus. Il ne change jamais.")
                } else if resumed {
                    tr("Fixed for this local draft.", "Fixe pour ce brouillon local.")
                } else {
                    tr("Fixed. Editing creates a new version and keeps the state.", "Fixe. Modifier crée une nouvelle version et garde l'état.")
                })),
                false,
                if is_new { input(&f.id, cx).w_full().id("rule-form-id").test_support().into_any_element() } else { div().text_role(roles::MONO, cx).text_color(t.fg_muted).child(d.id.clone()).into_any_element() },
                cx,
            ))
            .child(form_field(
                tr("Calendar", "Calendrier"),
                Some(hint(tr("HH:MM, 24-hour, in the chosen time zone. No day selected: every day.", "HH:MM sur 24 heures, dans le fuseau choisi. Aucun jour coché : tous les jours."))),
                false,
                div().flex().flex_col().gap(px(6.0)).child(div().flex().flex_wrap().gap(px(8.0)).child(input(&f.times, cx).w(px(200.0)).id("rule-form-times").test_support()).child(zone)).child(days),
                cx,
            ))
            .child(form_field(tr("Project", "Projet"), Some(hint(tr("Absolute folder path.", "Chemin absolu du dossier."))), false, input(&f.project, cx).w_full().id("rule-form-project").test_support(), cx))
            .child(form_field(tr("Prompt", "Consigne"), None, false, input(&f.prompt, cx).w_full().id("rule-form-prompt").test_support(), cx))
            .child(form_field(tr("Engine and rights", "Moteur et droits"), Some(hint(mode_text(d.mode))), false, div().flex().flex_wrap().gap(px(8.0)).child(engine).child(mode), cx))
            .child(form_field(
                tr("Limits", "Bornes"),
                Some(hint(tr(
                    "Runs per day · failures before pause (3 by default, stricter service limits apply) · minutes of work before the service stops the run, your approvals not counted · cost cap in dollars.",
                    "Exécutions par jour · échecs avant suspension (3 par défaut, les bornes plus strictes du service s'appliquent) · minutes de travail avant que le service arrête l'exécution, sans compter l'attente de tes accords · plafond de coût en dollars.",
                ))),
                false,
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(input(&f.per_day, cx).w(px(64.0)))
                    .child(input(&f.failures, cx).w(px(64.0)))
                    .child(input(&f.minutes, cx).w(px(64.0)))
                    .child(input(&f.cost, cx).w(px(96.0))),
                cx,
            ))
            .child(preview_view)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .child(Button::new("rule-form-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(cx.listener(|this, _, _, cx| this.close_form(cx))))
                    .child(
                        Button::new("rule-form-save")
                            .tone(Tone::Raised)
                            .label(if resumed {
                                tr("Update draft", "Mettre à jour le brouillon")
                            } else if is_new {
                                tr("Save as draft", "Enregistrer en brouillon")
                            } else {
                                tr("Save new version", "Enregistrer la version")
                            })
                            .disabled(!ready)
                            .when_some(self.keys.as_ref().filter(|_| ready), |b, keys| b.track_focus(keys.main()))
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            )
            .into_any_element()
    }

    fn migration_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let legacy = if self.demo {
            demo_legacy_entries()
        } else {
            self.store.read(cx).schedules.view.as_ref().map(|v| v.schedules.iter().map(|s| s.entry.clone()).collect())?
        };
        let registry = self.registry();
        let offered = registry.is_some() && self.writes() && !self.form_busy();
        let taken: Vec<String> = registry.map(|r| r.rules.into_iter().map(|r| r.id).collect()).unwrap_or_default();
        let report = migration_report(&legacy, inser_agents::settings::schedules::rules::DEFAULT_ZONE, &taken);
        let mut rows = vec![pending(migration_summary(&report), cx)];
        for line in report {
            let ok = line.spec.is_ok();
            let id = line.proposed_id.clone();
            let can = ok && offered && !taken.contains(&id);
            let (spec, legacy_id) = (line.spec.clone(), line.legacy_id.clone());
            rows.push(
                row()
                    .items_start()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(div().text_color(t.fg_muted).child(format!("{} → {}", line.legacy_id, line.proposed_id)))
                            .child(small(match &line.spec {
                                Ok(s) => tr_format!("Disabled · {}", "Désactivée · {}", calendar_text(&s.calendar)),
                                Err(e) => e.clone(),
                            }, if ok { t.fg_faint } else { t.diag_warning }, cx))
                            .children(line.notes.into_iter().map(|n| small(n, t.fg_faint, cx))),
                    )
                    .child(
                        Button::new(SharedString::from(format!("rule-migrate-{id}")))
                            .tone(Tone::Ghost)
                            .label(tr("Take over paused", "Reprendre suspendue"))
                            .disabled(!can)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let Ok(spec) = spec.clone() else { return };
                                let (id, legacy_id) = (id.clone(), legacy_id.clone());
                                let done = tr_format!("{id} taken over, paused. Review it before enabling.", "{id} reprise, suspendue. Relis-la avant de l'activer.");
                                this.act(cx, Action::Migrate { id, spec, legacy_id }, done);
                            })),
                    )
                    .into_any_element(),
            );
        }
        Some(group(rows, cx).into_any_element())
    }
}

impl Render for RulesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.form.is_none() && let Some(keys) = self.keys.take() {
            keys.closed(window, cx);
        }
        let t = *cx.tokens();
        let snapshot = self.registry();
        let mut rows: Vec<AnyElement> = Vec::new();
        if let Some(e) = &self.console_error {
            rows.push(small(tr_format!("Test double unavailable: {e}", "Double de test indisponible : {e}"), t.diag_error, cx).into_any_element());
        }
        let service_errors = self.service.error.iter().chain(self.service.view.iter().flat_map(|v| &v.errors));
        for (index, e) in service_errors.enumerate() {
            rows.push(
                div()
                    .id(SharedString::from(format!("rules-service-error-{index}")))
                    .role(gpui_kit::Role::Status)
                    .aria_label(SharedString::from(e.clone()))
                    .px(px(14.0))
                    .py(px(8.0))
                    .child(small(tr_format!("Background service: {e}", "Service en arrière-plan : {e}"), t.diag_warning, cx))
                    .into_any_element(),
            );
        }
        let mut editing_shown = false;
        match &snapshot {
            Some(snap) => {
                if !snap.unreadable.is_empty() {
                    rows.push(small(tr_format!("Unreadable entries left as is: {}", "Entrées illisibles laissées en l'état : {}", snap.unreadable.join(" · ")), t.diag_warning, cx).into_any_element());
                }
                if snap.rules.is_empty() {
                    rows.push(pending(tr("No scheduled rule yet.", "Aucune règle programmée."), cx));
                }
                for rule in &snap.rules {
                    if self.form.as_ref().and_then(|f| f.editing.as_ref()).is_some_and(|(id, _)| *id == rule.id) {
                        rows.push(self.form_view(window, cx));
                        editing_shown = true;
                    } else {
                        rows.push(self.rule_view(rule, &snap.occurrences, cx));
                    }
                }
            }
            // Le formulaire local affiche déjà la durée de conservation près du champ.
            None if self.form.as_ref().is_some_and(|f| matches!(f.target, SaveTo::Window(_))) => {}
            None => {
                rows.push(pending(
                    tr(
                        "Draft rules and preview dates here. Closing the window or switching profiles or hosts discards local drafts.",
                        "Rédige des règles et simule leurs dates ici. Fermer la fenêtre ou changer de profil ou d’hôte efface les brouillons locaux.",
                    ),
                    cx,
                ));
            }
        }
        // Même si un service a rejoint la fenêtre depuis, ses règles et les brouillons locaux restent distincts.
        for d in self.local.iter() {
            let original = d.clone();
            let id = &d.id;
            let line = match spec_of(d).and_then(|s| next_occurrences(&s, self.now_ms(), 3)) {
                Ok(lines) => lines.iter().map(|l| l.when.clone()).collect::<Vec<_>>().join(" · "),
                Err(e) => e,
            };
            rows.push(
                row()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(div().text_color(t.fg_muted).child(format!("{} · {}", d.name, d.id)))
                            .child(small(tr_format!("Local draft · preview: {line}", "Brouillon local · simulation : {line}"), t.fg_faint, cx)),
                    )
                    .child(
                        Button::new(SharedString::from(format!("rule-local-edit-{id}")))
                            .label(tr("Reopen", "Reprendre"))
                            .name(tr_format!("Reopen local draft {id}", "Reprendre le brouillon local {id}"))
                            .disabled(self.form_busy())
                            .on_click(cx.listener(move |this, _, window, cx| this.resume_local(&original, window, cx))),
                    )
                    .into_any_element(),
            );
            if self.form.as_ref().is_some_and(|f| matches!(&f.target, SaveTo::Window(Some(r)) if Rc::ptr_eq(r, d))) {
                rows.push(self.form_view(window, cx));
                editing_shown = true;
            }
        }
        if self.form.is_some() && !editing_shown {
            rows.push(self.form_view(window, cx));
        } else {
            let held = self.form_busy() || !self.writes();
            rows.push(add_row_focused("rules-add", tr("New rule", "Nouvelle règle"), held, Some(self.add_focus.clone()), cx.listener(|this, _, window, cx| this.open_form(None, window, cx)), cx));
        }
        let dismiss = cx.listener(|this: &mut Self, _, _, cx| {
            this.error = None;
            cx.notify();
        });
        let capability = self.capability_view(cx);
        let migration = self.migration_view(cx);
        div()
            .id("agents-rules")
            .child(section(
                "agents-rules-capability",
                tr("Background service", "Service en arrière-plan"),
                Some(div().child(if self.demo { tr("test double", "double de test") } else { tr("service", "service") }).into_any_element()),
                true,
                capability,
                cx,
            ))
            .children(action_error("agents-rules-error", self.error.as_deref(), dismiss, cx))
            .when_some(self.message.clone(), |d, m| d.child(div().id("agents-rules-message").role(gpui_kit::Role::Status).mt(px(8.0)).child(small(m, t.fg_muted, cx))))
            .child(section("agents-rules-list", tr("Rules", "Règles"), None, false, group(rows, cx), cx))
            .when_some(migration, |d, m| {
                d.child(section("agents-rules-migration", tr("Old schedules · migration disabled", "Anciennes planifications · migration désactivée"), None, false, m, cx))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sans recette visuelle demandée, aucune console : la page ne pilote aucun registre.
    #[gpui_kit::test]
    fn sans_recette_aucune_console_ni_ancien_appel(cx: &mut gpui_kit::TestAppContext) {
        let store = crate::test_support::fresh(cx);
        let panel = cx.new(|cx| RulesPanel::new(store.clone(), cx));
        panel.update(cx, |p, cx| {
            assert!(!p.is_demo());
            assert!(p.console.is_none());
            let lines = p.capability(cx);
            assert!(lines.block.is_some(), "refus affiché sans service capable");
            assert_eq!(lines.host, "Background service: bound to the window.");
        });
        assert!(store.read_with(cx, |s, _| s.schedules.view.is_none()), "aucune lecture de l'ancien transport");
    }

    /// Rédaction hors ligne : brouillon local, simulation, refus d'activation expliqué.
    #[gpui_kit::test]
    fn redaction_hors_ligne_et_refus(cx: &mut gpui_kit::TestAppContext) {
        let store = crate::test_support::fresh(cx);
        let (panel, cx) = cx.add_window_view(|_, cx| RulesPanel::new(store.clone(), cx));
        panel.update_in(cx, |p, window, cx| {
            p.open_form(None, window, cx);
            let f = p.form.as_ref().unwrap();
            for (input, value) in [(&f.name, "Nuit"), (&f.id, "nuit"), (&f.times, "02:30"), (&f.project, "/tmp/projet-fictif"), (&f.prompt, "Relis les tests.")] {
                input.update(cx, |s, cx| s.set_value(value.to_string(), window, cx));
            }
            p.submit(cx);
            assert!(p.form.is_none());
            assert_eq!(p.local.len(), 1);
            assert!(p.message.as_deref().is_some_and(|m| m.contains("this window only")));
            p.act(cx, Action::Activate { id: "nuit".into(), seen_revision: 1 }, String::new());
            assert!(p.error.as_deref().is_some_and(|e| e.contains("no idempotent admission")));
        });
    }

    fn fill_night(panel: &mut RulesPanel, id: &str, prompt: &str, window: &mut Window, cx: &mut Context<RulesPanel>) {
        panel.open_form(None, window, cx);
        let f = panel.form.as_ref().unwrap();
        for (input, value) in [(&f.name, "Nuit"), (&f.id, id), (&f.times, "02:30"), (&f.project, "/tmp/projet-fictif"), (&f.prompt, prompt)] {
            input.update(cx, |s, cx| s.set_value(value.to_string(), window, cx));
        }
    }

    #[gpui_kit::test]
    fn dev_ins_273_navigation_dans_le_panneau_de_reglages(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{Bounds, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
        let store = crate::test_support::fresh(cx);
        store.update(cx, |s, cx| {
            s.harness_methods = Some(HashSet::new());
            s.open_settings(Some(SettingsPage::Named(NamedPage::Schedules)), cx);
        });
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(1200.0), px(1800.0)) })),
            ..Default::default()
        };
        let (window, _) = cx.update(|cx| gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| crate::screen::SettingsPanel::new(w, cx))).unwrap());
        let click = |cx: &mut gpui_kit::TestAppContext, id: &'static str| {
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                w.click(id, cx);
            }).unwrap();
            cx.run_until_parked();
        };
        for (id, prompt) in [("nuit", "PRUNE"), ("matin", "POMME")] {
            click(cx, "rules-add");
            for (field, text) in [
                ("rule-form-name", "Relecture"), ("rule-form-id", id), ("rule-form-times", "02:30"),
                ("rule-form-project", if cfg!(windows) { "C:/projet-fictif" } else { "/tmp/projet-fictif" }), ("rule-form-prompt", prompt),
            ] {
                click(cx, field);
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    if field == "rule-form-project" {
                        w.press(if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" }, cx);
                    }
                    w.input(text, cx);
                }).unwrap();
            }
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert!(w.try_find("rule-form-invalid").is_none(), "{:?}", w.find("rule-form-invalid").label());
            }).unwrap();
            click(cx, "rule-form-save");
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert!(w.try_find("rule-form-save").is_none(), "la saisie n'a pas été validée");
            }).unwrap();
        }
        let check = |cx: &mut gpui_kit::TestAppContext, present: bool| {
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                for id in ["rule-local-edit-nuit", "rule-local-edit-matin"] {
                    assert_eq!(w.try_find(id).is_some(), present, "{id}");
                }
            }).unwrap();
        };
        check(cx, true);
        click(cx, "rule-local-edit-nuit");
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("rule-form-save").is_some());
        }).unwrap();
        for page in [NamedPage::Defaults, NamedPage::Schedules] {
            store.update(cx, |s, cx| s.show_settings_page(SettingsPage::Named(page), cx));
            cx.run_until_parked();
            check(cx, page == NamedPage::Schedules);
        }
        cx.update_window(window, |_, w, _| assert!(w.try_find("rule-form-save").is_none())).unwrap();
    }

    #[gpui_kit::test]
    fn dev_ins_273_navigation_sans_partager_la_fenetre_ou_le_profil(cx: &mut gpui_kit::TestAppContext) {
        use super::super::SchedulesPage;
        let store = crate::test_support::fresh(cx);
        store.update(cx, |s, _| s.harness_methods = Some(HashSet::new()));
        let local = LocalRules::default();
        let open = |cx: &mut gpui_kit::TestAppContext| cx.update(|cx| {
            gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| SchedulesPage::new(w, cx))).unwrap().0
        });
        let (one, other) = (open(cx), open(cx));
        let mount = |window, cx: &mut gpui_kit::TestAppContext| cx.update_window(window, |_, w, cx| {
            let page = cx.new(|cx| SchedulesPage::with_local(local.clone(), w, cx));
            page.read(cx).rules.clone()
        }).unwrap();
        let original = mount(one, cx);
        cx.update_window(one, |_, w, cx| original.update(cx, |p, cx| {
            fill_night(p, "nuit", "PRUNE", w, cx);
            p.submit(cx);
            fill_night(p, "matin", "NON VALIDÉ", w, cx);
        })).unwrap();
        let old = original.downgrade();
        drop(original);
        cx.run_until_parked();
        assert!(old.upgrade().is_none(), "le partage ne conserve pas le panneau");
        assert!(mount(other, cx).read_with(cx, |p, _| p.local.is_empty()));
        let back = mount(one, cx);
        back.read_with(cx, |p, _| {
            assert_eq!(p.local.len(), 1);
            assert_eq!(p.local[0].prompt, "PRUNE");
            assert!(p.form.is_none() && p.message.is_none() && p.confirming.is_none());
            assert!(p.copies.is_empty() && p.service.view.is_none());
        });
        // Un geste de l'ancienne page arrive après celui de la nouvelle.
        let newer = mount(one, cx);
        for (page, prompt) in [(&back, "ANCIENNE"), (&newer, "POIRE")] {
            cx.update_window(one, |_, w, cx| page.update(cx, |p, cx| {
                let saved = p.local[0].clone();
                p.resume_local(&saved, w, cx);
                p.form.as_ref().unwrap().prompt.update(cx, |s, cx| s.set_value(prompt, w, cx));
            })).unwrap();
        }
        newer.update(cx, |p, cx| p.submit(cx));
        back.update(cx, |p, cx| {
            p.submit(cx);
            assert_eq!(p.error, Some(local_conflict()));
            assert_eq!(p.form.as_ref().unwrap().current(cx).prompt, "ANCIENNE");
        });
        assert_eq!(mount(one, cx).read_with(cx, |p, _| p.local[0].prompt.clone()), "POIRE");
        store.update(cx, |s, cx| {
            s.bash = true;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(back.read_with(cx, |p, _| p.local.is_empty() && p.form.is_none()));
        assert!(mount(one, cx).read_with(cx, |p, _| p.local.is_empty()));
        store.update(cx, |s, cx| {
            s.bash = false;
            s.epoch += 1;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(mount(one, cx).read_with(cx, |p, _| p.local.is_empty()));
    }

    #[gpui_kit::test]
    fn dev_ins_273_un_doublon_garde_les_deux_consignes(cx: &mut gpui_kit::TestAppContext) {
        let store = crate::test_support::fresh(cx);
        store.update(cx, |s, _| s.bash = true);
        let (panel, cx) = cx.add_window_view(|_, cx| RulesPanel::new(store.clone(), cx));
        panel.update_in(cx, |p, window, cx| {
            fill_night(p, "nuit", "PRUNE", window, cx);
            p.submit(cx);
            for id in ["nuit", " nuit "] {
                fill_night(p, id, "POMME", window, cx);
                p.submit(cx);
                assert_eq!(p.local.len(), 1);
                assert_eq!(p.local[0].prompt, "PRUNE");
                assert_eq!(p.form.as_ref().unwrap().current(cx).prompt, "POMME");
                assert!(p.error.as_ref().is_some_and(|e| e.contains("nuit")));
                p.close_form(cx);
            }
            fill_night(p, " matin ", "POMME", window, cx);
            p.submit(cx);
            assert_eq!(p.local[1].id, "matin");
            assert_eq!(p.local[1].prompt, "POMME");
            assert!(p.error.is_none() && p.store.read(cx).is_bash());
        });
    }

    #[gpui_kit::test]
    fn dev_ins_273_identifiant_local_conforme_au_registre(cx: &mut gpui_kit::TestAppContext) {
        let store = crate::test_support::fresh(cx);
        let (panel, cx) = cx.add_window_view(|_, cx| RulesPanel::new(store.clone(), cx));
        panel.update_in(cx, |p, window, cx| {
            for id in ["", "  ", "Nuit", "2nuits", "n uit", &"a".repeat(41)] {
                fill_night(p, id, "PRUNE", window, cx);
                p.submit(cx);
                assert!(p.local.is_empty() && p.form.is_some() && p.error.is_some(), "{id:?}");
                p.close_form(cx);
            }
            fill_night(p, &"a".repeat(40), "PRUNE", window, cx);
            p.submit(cx);
            assert_eq!(p.local.len(), 1);
        });
    }

    #[gpui_kit::test]
    fn dev_ins_273_une_relecture_du_service_ne_change_pas_la_destination(cx: &mut gpui_kit::TestAppContext) {
        let store = crate::test_support::fresh(cx);
        let (panel, cx) = cx.add_window_view(|_, cx| RulesPanel::new(store.clone(), cx));
        panel.update_in(cx, |p, window, cx| {
            fill_night(p, "nuit", "PRUNE", window, cx);
            p.receive(p.service.asked, Ok(Some(service_view(true, vec![], vec![]))), None, cx);
            p.submit(cx);
            assert_eq!(p.local.len(), 1, "démarré dans la fenêtre, gardé dans la fenêtre");
            assert!(p.form.is_none() && !p.service.busy && p.registry().unwrap().rules.is_empty());
            let original = p.local[0].clone();
            p.resume_local(&original, window, cx);
            p.receive(p.service.asked, Ok(Some(service_view(true, vec![], vec![]))), Some("ok".into()), cx);
            let f = p.form.as_ref().expect("un retour du service ne ferme pas la reprise locale");
            f.prompt.update(cx, |s, cx| s.set_value("POIRE", window, cx));
            p.submit(cx);
            assert_eq!(p.local[0].prompt, "POIRE");
            assert!(p.form.is_none() && !p.service.busy && p.registry().unwrap().rules.is_empty());
        });
    }

    #[gpui_kit::test]
    fn dev_ins_273_reprendre_depuis_la_ligne_bash(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let store = crate::test_support::fresh(cx);
        cx.update(crate::screen::init);
        store.update(cx, |s, _| s.bash = true);
        let (panel, cx) = cx.add_window_view(|_, cx| RulesPanel::new(store.clone(), cx));
        panel.update_in(cx, |p, window, cx| {
            fill_night(p, "nuit", "PRUNE", window, cx);
            p.submit(cx);
            fill_night(p, "matin", "POMME", window, cx);
            p.submit(cx);
        });
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("rule-local-edit-nuit").label(), Some("Reopen local draft nuit"));
            w.click("rule-local-edit-nuit", cx);
        });
        panel.update_in(cx, |p, window, cx| {
            let f = p.form.as_ref().unwrap();
            f.prompt.update(cx, |s, cx| s.set_value("ANNULER", window, cx));
        });
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("rule-form-save").label(), Some("Update draft"));
            w.press("escape", cx);
        });
        cx.run_until_parked();
        assert!(panel.read_with(cx, |p, _| p.form.is_none() && p.local[0].prompt == "PRUNE"));
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.click("rule-local-edit-nuit", cx);
        });
        panel.update_in(cx, |p, window, cx| {
            let f = p.form.as_ref().unwrap();
            assert_eq!(f.current(cx), *p.local[0]);
            f.prompt.update(cx, |s, cx| s.set_value("POIRE", window, cx));
            p.submit(cx);
            assert_eq!(p.local.len(), 2);
            assert_eq!(p.local[0].prompt, "POIRE");
            assert_eq!(p.local[1].prompt, "POMME");
            assert!(p.store.read(cx).is_bash() && !p.service.busy);
        });
    }

    #[gpui_kit::test]
    fn dev_ins_273_une_ancienne_ligne_ne_remplace_jamais_une_version_recente(cx: &mut gpui_kit::TestAppContext) {
        let store = crate::test_support::fresh(cx);
        let (panel, cx) = cx.add_window_view(|_, cx| RulesPanel::new(store.clone(), cx));
        panel.update_in(cx, |p, window, cx| {
            fill_night(p, "nuit", "PRUNE", window, cx);
            p.patch(cx, |d| {
                d.days = vec![Weekday::Sun];
                d.model = "modèle-test".into();
                d.mode = RunMode::Auto;
                d.max_runs_total = "12".into();
            });
            p.submit(cx);
            let original = p.local[0].clone();
            p.resume_local(&original, window, cx);
            assert_eq!(p.form.as_ref().unwrap().current(cx), *original);
            let input = p.form.as_ref().unwrap().prompt.clone();
            input.update(cx, |s, cx| s.set_value("POIRE", window, cx));
            p.open_form(None, window, cx);
            p.resume_local(&original, window, cx);
            Rc::make_mut(&mut p.local)[0] = Rc::new(RuleDraft { prompt: "CERISE".into(), ..(*original).clone() });
            p.submit(cx);
            assert_eq!(p.local[0].prompt, "CERISE");
            assert_eq!(p.form.as_ref().unwrap().current(cx).prompt, "POIRE");
            assert_eq!(p.error, Some(local_conflict()));
            p.close_form(cx);
            p.resume_local(&original, window, cx);
            assert!(p.form.is_none() && p.error.is_some());
            assert!(p.copies.is_empty());
        });
    }

    #[gpui_kit::test]
    fn dev_ins_273_le_formulaire_du_registre_ne_suit_pas_un_autre_hote(cx: &mut gpui_kit::TestAppContext) {
        let store = crate::test_support::fresh(cx);
        store.update(cx, |s, _| {
            s.link = HarnessLink::Ready;
            s.service_link = Some(inser_core::harness::service::Connection { generation: 4, cursor: 0, writer: true, interrupted: false, uncertain: 0 });
        });
        let (panel, cx) = cx.add_window_view(|_, cx| RulesPanel::new(store.clone(), cx));
        panel.update_in(cx, |p, window, cx| {
            p.receive(p.service.asked, Ok(Some(service_view(true, vec![], vec![]))), None, cx);
            fill_night(p, "nuit", "PRUNE", window, cx);
            let form = p.form.as_ref().unwrap();
            assert!(p.validate_form(form, &form.current(cx), cx).is_ok());
        });
        store.update(cx, |s, cx| {
            s.bash = true;
            s.service_link = None;
            cx.notify();
        });
        cx.run_until_parked();
        panel.update(cx, |p, cx| {
            p.submit(cx);
            assert!(p.error.is_some() && p.local.is_empty() && p.registry().is_none() && !p.service.busy);
            assert_eq!(p.form.as_ref().unwrap().current(cx).prompt, "PRUNE");
        });
    }

    #[gpui_kit::test]
    fn dev_ins_273_bash_explique_la_simulation_sans_proposer_le_service_kernel(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_core::i18n::{Language, with_language};
        let store = crate::test_support::fresh(cx);
        store.update(cx, |s, _| s.bash = true);
        let (panel, cx) = cx.add_window_view(|_, cx| RulesPanel::new(store.clone(), cx));
        panel.update_in(cx, |p, window, cx| {
            p.outside.summary = Some(Ok(outside(Mode::Persistent, Owner::Absent)));
            fill_night(p, "nuit", "PRUNE", window, cx);
            p.submit(cx);
            fill_night(p, " nuit ", "POMME", window, cx);
        });
        for language in Language::ALL {
            with_language(language, || cx.update(|w, cx| {
                w.render_frame(cx);
                assert!(w.find("rules-host").label().unwrap().contains("Bash"));
                assert!(w.find("rules-admission").label().unwrap().contains("Kernel"));
                assert!(w.find("rules-blocked").label().unwrap().contains(tr("window only", "fenêtre seulement")));
                assert!(w.try_find("rules-service-start").is_none());
                assert!(w.find("rule-form-invalid").label().unwrap().contains(tr("already uses nuit", "utilise déjà nuit")));
                w.click("rule-form-save", cx);
            }));
        }
        panel.update(cx, |p, cx| {
            assert!(p.error.is_none(), "le bouton inactif ne tente aucune validation");
            assert_eq!(p.local[0].prompt, "PRUNE");
            assert_eq!(p.form.as_ref().unwrap().current(cx).prompt, "POMME");
        });
    }

    fn service_view(writer: bool, rules: Vec<Rule>, occurrences: Vec<core::Occurrence>) -> RegistryView {
        let profile = std::path::PathBuf::from("/tmp/profil-fictif");
        RegistryView {
            now_ms: 1_806_058_800_000,
            capability: core::HostCapability {
                profile: profile.clone(),
                mode: inser_core::harness::service::Mode::Persistent,
                generation: Some(4),
                writer,
                admission: core::Admission::Guaranteed,
            },
            limits: core::ServiceLimits::default(),
            registry: Snapshot { profile, rules, occurrences, ..Snapshot::default() },
            errors: Vec::new(),
        }
    }

    /// US61 · le registre vient du service : la page montre ses règles, garde le formulaire tant que
    /// le geste n'a pas sa réponse, dit son refus, et n'offre aucun geste à une fenêtre qui consulte.
    #[gpui_kit::test]
    fn registre_du_service_gestes_et_refus(cx: &mut gpui_kit::TestAppContext) {
        let store = crate::test_support::fresh(cx);
        let link = |writer| inser_core::harness::service::Connection { generation: 4, cursor: 0, writer, interrupted: false, uncertain: 0 };
        store.update(cx, |s, _| {
            s.link = inser_agents::store::HarnessLink::Ready;
            s.service_link = Some(link(true));
        });
        let (panel, cx) = cx.add_window_view(|_, cx| RulesPanel::new(store.clone(), cx));
        let mut rule = {
            let draft = RuleDraft { id: "nuit".into(), name: "Nuit".into(), times: "02:30".into(), prompt: "Relis les tests.".into(), ..new_draft("claude", "/tmp/projet-fictif") };
            Rule {
                id: "nuit".into(),
                versions: vec![core::Version { revision: 1, created_ms: 0, origin: core::Origin::Created, spec: spec_of(&draft).unwrap() }],
                state: RuleState::Paused { reason: core::PauseReason::Uncertain, since_ms: 0 },
                consecutive_failures: 0,
                runs_total: 1,
                cost_micros: 0,
                running: None,
                day: None,
                day_runs: 0,
            }
        };
        let mut run = core::Occurrence::reserved("nuit", "20270326T0230", "2027-03-26 02:30", 0, 1, 3);
        run.outcome = core::Outcome::Finished {
            receipt: "desk-1-a".into(), status: core::RunStatus::Failed, cost_micros: Some(42_000), pending: vec![], reason: Some(core::EndReason::TimeLimit),
        };
        panel.update_in(cx, |p, window, cx| {
            assert_eq!(p.service.link.map(|(generation, writes, _)| (generation, writes)), Some((4, true)));
            assert!(p.capability(cx).block.is_some(), "avant la réponse du service, rien n'est promis");
            // Une réponse d'une demande remplacée est ignorée.
            let asked = p.service.asked;
            p.receive(asked + 1, Ok(None), None, cx);
            p.receive(asked, Ok(Some(service_view(true, vec![rule.clone()], vec![run.clone()]))), None, cx);
            let lines = p.capability(cx);
            assert_eq!((lines.block, lines.admission.as_str()), (None, "Idempotent admission: available."));
            assert!(lines.host.contains("this window writes to the profile"), "{}", lines.host);
            let snap = p.registry().unwrap();
            let history = history_by_version(&snap.rules[0], &snap.occurrences);
            assert_eq!(history[0].lines[0].text, "Failed · stopped at the rule's time limit · cost $0.04");
            assert!(reactivation_note(&snap.rules[0]).is_some_and(|n| n.contains("never sent again")));
            p.history.insert("nuit".into());
            // Le geste est en route : le formulaire reste, puis se ferme avec la réponse.
            p.open_form(Some(&rule), window, cx);
            p.service.busy = true;
            p.receive(p.service.asked, Err("La règle a changé".into()), Some("ok".into()), cx);
            assert!(p.form.is_some() && !p.service.busy);
            assert_eq!(p.error.as_deref(), Some("La règle a changé"));
            rule.state = RuleState::Active { since_ms: 0, revision: 1 };
            p.receive(p.service.asked, Ok(Some(service_view(true, vec![rule.clone()], vec![run.clone()]))), Some("enregistrée".into()), cx);
            assert!(p.form.is_none() && p.error.is_none());
            assert_eq!(p.message.as_deref(), Some("enregistrée"));
        });
        cx.run_until_parked();
        // Une relecture manquée garde la dernière vue et le dit ; une fenêtre qui consulte ne change rien.
        store.update(cx, |s, cx| {
            s.service_link = Some(link(false));
            cx.notify();
        });
        cx.run_until_parked();
        panel.update_in(cx, |p, _, cx| {
            assert!(!p.writes() && p.registry().is_some());
            assert!(p.capability(cx).host.contains("read-only here") && p.capability(cx).block.is_none(), "le service fait toujours partir les règles");
            p.receive(p.service.asked, Err("occupé".into()), None, cx);
            assert_eq!(p.service.error.as_deref(), Some("occupé"));
            assert!(p.registry().is_some());
        });
        cx.run_until_parked();
        store.update(cx, |s, cx| {
            s.service_link = None;
            cx.notify();
        });
        cx.run_until_parked();
        panel.update_in(cx, |p, _, _| assert!(p.registry().is_none(), "sans service, retour aux brouillons locaux"));
    }

    fn outside(mode: Mode, owner: Owner) -> ServiceSummary {
        ServiceSummary {
            view: inser_core::harness::service::ServiceView {
                incompatible: None, mode: Ok(mode), owner, interrupted: None, uncertain: Vec::new(), last_failure: None, stopped: false,
            },
            available: true,
            bound_running: false,
            host: None,
        }
    }

    /// Service choisi mais arrêté : la page le dit, le démarre sur place, et ses phrases passent à la
    /// ligne dans la carte. Seul un profil lié est dit lié.
    #[gpui_kit::test]
    fn service_arrete_dit_et_demarrable_dans_la_largeur(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{Bounds, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
        use inser_core::i18n::{Language, with_language};
        cx.executor().allow_parking();
        let store = crate::test_support::fresh(cx);
        // Un cœur sans commande de service : « Démarrer » l'atteint, et son refus revient à la page.
        let root = tempfile::tempdir().unwrap();
        let core = std::sync::Arc::new(inser_core::Core::new(inser_core::Paths { data_dir: Some(root.path().join("data")), local_data_dir: Some(root.path().join("local")) }).unwrap());
        cx.update(|cx| cx.set_global(inser_ui::core::CoreHandle(core)));
        let width = 460.0;
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(width), px(900.0)) })),
            ..Default::default()
        };
        let (window, panel) = cx.update(|cx| {
            let mut panel = None;
            let (window, _) = gpui_kit::open_window(options, cx, |_, cx| {
                let view = cx.new(|cx| RulesPanel::new(store.clone(), cx));
                panel = Some(view.clone());
                view
            })
            .unwrap();
            (window, panel.unwrap())
        });
        panel.update(cx, |p, _| p.outside.summary = Some(Ok(outside(Mode::Persistent, Owner::Absent))));
        for language in Language::ALL {
            with_language(language, || {
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    let line = |id: &'static str| w.find(id).label().unwrap_or_default().to_string();
                    let (host, block) = (line("rules-host"), line("rules-blocked"));
                    assert!(host.contains(tr("Background service stopped", "Service en arrière-plan arrêté")), "{host}");
                    assert!(block.contains(tr("The background service is not running", "Le service en arrière-plan ne tourne pas")), "{block}");
                    for said in [&host, &block, &line("rules-admission")] {
                        assert!(!said.contains(tr("bound to the window", "lié à la fenêtre")) && !said.contains(tr("cannot admit", "ne peut pas encore admettre")), "{said}");
                        assert!(!said.contains(tr("no idempotent admission", "ne garantit pas à la fois un départ unique")), "{said}");
                    }
                    for id in ["rules-host", "rules-admission", "rules-blocked", "rules-service-start"] {
                        let bounds = w.find(id).bounds();
                        assert!(bounds.right() <= px(width - 14.0) && bounds.left() >= px(14.0), "{id} : {bounds:?}");
                    }
                    let block = w.find("rules-blocked").bounds();
                    assert!(block.size.height > px(30.0), "la phrase passe à la ligne : {block:?}");
                    let add = w.find("rules-add").bounds();
                    assert_eq!((add.left(), add.right()), (px(4.0), px(width - 4.0)), "survol de « Nouvelle règle » en retrait");
                })
                .unwrap();
            });
        }
        cx.update_window(window, |_, w, cx| w.click("rules-service-start", cx)).unwrap();
        for _ in 0..200 {
            cx.run_until_parked();
            if panel.read_with(cx, |p, _| p.error.is_some()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panel.update(cx, |p, cx| {
            assert!(p.error.as_deref().is_some_and(|e| e.starts_with("Could not start the service: ")), "{:?}", p.error);
            // Les autres états, sans lien.
            let mut said = |summary| {
                p.outside.summary = Some(summary);
                p.capability(cx)
            };
            let bound = said(Ok(outside(Mode::Bound, Owner::Absent)));
            assert!(bound.host.contains("bound to the window") && bound.block.is_some());
            let running = said(Ok(outside(Mode::Persistent, Owner::Running { generation: 2, pid: 1 })));
            assert_eq!(running.block, None, "le service fait partir les règles sans cette fenêtre");
            assert!(running.host.contains("running (start 2)"), "{}", running.host);
            let unreadable = said(Err("mode.json is unreadable".into()));
            assert!(unreadable.host.contains("unreadable") && unreadable.block.is_some());
        });
    }

    /// Une règle Auto dans un projet sans copie possible : dite à l'enregistrement, au test et à
    /// l'activation, qui ne se confirme pas. Une lecture impossible n'affirme rien et ne bloque rien.
    #[gpui_kit::test]
    fn une_regle_auto_sans_copie_previent_avant_l_echeance(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let store = crate::test_support::fresh(cx);
        store.update(cx, |s, _| {
            s.link = inser_agents::store::HarnessLink::Ready;
            s.service_link = Some(inser_core::harness::service::Connection { generation: 4, cursor: 0, writer: true, interrupted: false, uncertain: 0 });
        });
        let (panel, cx) = cx.add_window_view(|_, cx| RulesPanel::new(store.clone(), cx));
        let rule = |id: &str, mode: RunMode| {
            let draft = RuleDraft { id: id.into(), name: id.into(), times: "02:30".into(), prompt: "Corrige.".into(), mode, ..new_draft("claude", "/tmp/projet-fictif") };
            Rule {
                id: id.into(),
                versions: vec![core::Version { revision: 1, created_ms: 0, origin: core::Origin::Created, spec: spec_of(&draft).unwrap() }],
                state: RuleState::Draft,
                consecutive_failures: 0,
                runs_total: 0,
                cost_micros: 0,
                running: None,
                day: None,
                day_runs: 0,
            }
        };
        const PROJECT: &str = "/tmp/projet-fictif";
        let activate = Some(Pending::Activate { id: "auto".into(), revision: 1 });
        let asked = panel.update(cx, |p, cx| {
            p.receive(p.service.asked, Ok(Some(service_view(true, vec![rule("auto", RunMode::Auto), rule("plan", RunMode::Plan)], vec![]))), None, cx);
            p.confirming = activate.clone();
            let old = p.ask_copy(PROJECT);
            let asked = p.ask_copy(PROJECT);
            p.copy_answered(PROJECT, old, Ok(None), cx);
            assert_eq!(p.copies[PROJECT].1, ProjectCopy::Reading, "une réponse dépassée est ignorée");
            asked
        });
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.find("rule-copy-auto").label().unwrap().starts_with("Checking that this project"));
            assert!(w.try_find("rule-copy-plan").is_none(), "Plan ne demande aucune copie");
        });
        panel.update(cx, |p, cx| {
            p.copy_answered(PROJECT, asked, Ok(Some("Une session y a travaillé.".into())), cx);
            assert_eq!(p.confirming, None, "l'activation qui ne ferait partir que des refus se referme");
        });
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("rule-copy-auto").label(), Some("This rule cannot run: Une session y a travaillé."));
            assert!(w.try_find("rule-copy-plan").is_none());
        });
        panel.update(cx, |p, cx| {
            p.confirming = activate.clone();
            let asked = p.ask_copy(PROJECT);
            p.copy_answered(PROJECT, asked, Err("délai dépassé".into()), cx);
            assert_eq!(p.confirming, activate, "sans réponse, l'utilisateur décide");
            assert!(p.copy_of(&rule("auto", RunMode::Auto).versions[0].spec.destination).unwrap().line().unwrap().0.starts_with("Could not check"));
            let asked = p.ask_copy(PROJECT);
            p.copy_answered(PROJECT, asked, Ok(None), cx);
            assert_eq!(p.copies[PROJECT].1.line(), None);
        });
    }

    /// L'historique ouvre la session de l'exécution ; supprimée, il le dit sous la ligne. Un créneau
    /// sauté n'a rien à ouvrir.
    #[gpui_kit::test]
    fn l_historique_ouvre_la_session_ou_dit_qu_elle_manque(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        const KEPT: &str = "desk-1798000000000-aaaaaa";
        let store = crate::test_support::fresh(cx);
        store.update(cx, |s, _| {
            s.link = HarnessLink::Ready;
            s.view = View::Settings;
            s.service_link = Some(inser_core::harness::service::Connection { generation: 4, cursor: 0, writer: true, interrupted: false, uncertain: 0 });
            s.tasks.insert(KEPT.into(), serde_json::from_value(serde_json::json!({ "taskId": KEPT, "repo": "/tmp/p", "engine": "claude", "state": "idle" })).unwrap());
        });
        let (panel, cx) = cx.add_window_view(|_, cx| RulesPanel::new(store.clone(), cx));
        let run = |day: u32, outcome: core::Outcome| {
            let mut run = core::Occurrence::reserved("nuit", &format!("202612{day:02}T0230"), "x", i64::from(day), 1, 1);
            run.outcome = outcome;
            run
        };
        let finished = |receipt: &str| core::Outcome::Finished { receipt: receipt.into(), status: core::RunStatus::Succeeded, cost_micros: Some(60_000), pending: vec![], reason: None };
        panel.update(cx, |p, cx| {
            let draft = RuleDraft { id: "nuit".into(), name: "Nuit".into(), times: "02:30".into(), prompt: "Relis.".into(), ..new_draft("claude", "/tmp/projet-fictif") };
            let rule = Rule {
                id: "nuit".into(),
                versions: vec![core::Version { revision: 1, created_ms: 0, origin: core::Origin::Created, spec: spec_of(&draft).unwrap() }],
                state: RuleState::Draft, consecutive_failures: 0, runs_total: 0, cost_micros: 0, running: None, day: None, day_runs: 0,
            };
            let runs = vec![run(1, finished("desk-1798000000000-bbbbbb")), run(2, finished(KEPT)), run(3, core::Outcome::Skipped { reason: core::SkipReason::Overlap })];
            p.receive(p.service.asked, Ok(Some(service_view(true, vec![rule], runs))), None, cx);
            p.history.insert("nuit".into());
        });
        // La plus récente d'abord : sautée, gardée, supprimée.
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.find("rule-log-nuit-0-1").label().unwrap().starts_with("Open the session · "));
            assert!(!w.find("rule-log-nuit-0-0").label().unwrap().starts_with("Open"));
            w.click("rule-log-nuit-0-2", cx);
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("rule-log-missing-nuit-0-2").label(), Some("This session was deleted. The rule keeps its result here."));
            assert!(store.read(cx).view == View::Settings, "on reste sur l'historique");
            w.click("rule-log-nuit-0-1", cx);
        });
        cx.run_until_parked();
        store.read_with(cx, |s, _| {
            assert!(s.view == View::Sessions);
            assert_eq!(s.shown_panes().to_vec(), [KEPT.to_string()]);
        });
        panel.read_with(cx, |p, _| assert_eq!(p.unopened, None));
    }

    #[derive(Clone)]
    struct TestClock(std::rc::Rc<std::cell::Cell<i64>>);

    impl core::Clock for TestClock {
        fn now_ms(&self) -> i64 {
            self.0.get()
        }
    }

    /// Hôte de test strict : admet chaque clé une fois.
    struct TestHost(std::path::PathBuf, Vec<String>);

    impl core::Host for TestHost {
        fn capability(&self) -> core::HostCapability {
            core::HostCapability {
                profile: self.0.clone(),
                mode: inser_core::harness::service::Mode::Persistent,
                generation: Some(1),
                writer: true,
                admission: core::Admission::Guaranteed,
            }
        }
        fn admit(&mut self, request: &core::AdmissionRequest) -> Result<String, core::AdmitError> {
            assert!(!self.1.contains(&request.key), "seconde admission du même créneau");
            self.1.push(request.key.clone());
            Ok(format!("reçu-{}", self.1.len()))
        }
        fn lookup(&mut self, key: &str, _: i64) -> core::Lookup {
            if self.1.iter().any(|k| k == key) { core::Lookup::Admitted("reçu".into()) } else { core::Lookup::Absent }
        }
    }

    /// Parcours rendu : rédiger, tester, activer après confirmation, suspendre, modifier (la pause
    /// reste), archiver, reprendre une ancienne planification suspendue ; FR et EN.
    #[gpui_kit::test]
    fn parcours_rendu_sur_console_de_test(cx: &mut gpui_kit::TestAppContext) {
        let store = crate::test_support::fresh(cx);
        let tmp = tempfile::tempdir().unwrap();
        let profile = std::path::absolute(tmp.path().join("profil-fictif")).unwrap();
        let dir = tmp.path().join("profil-fictif.service").join("schedules");
        // Vendredi 26 mars 2027, 12:00 à Paris : l'omission du dimanche est parmi les prochaines.
        let clock = TestClock(std::rc::Rc::new(std::cell::Cell::new(1_806_058_800_000)));
        let scheduler = core::Scheduler::open(&dir, &profile, TestHost(profile.clone(), Vec::new()), clock.clone(), core::ServiceLimits::default()).unwrap();
        let (panel, cx) = cx.add_window_view(|_, cx| RulesPanel::with_console(store.clone(), Box::new(scheduler), cx));
        panel.update_in(cx, |p, window, cx| {
            assert!(p.capability(cx).block.is_none());
            p.open_form(None, window, cx);
            let f = p.form.as_ref().unwrap();
            for (input, value) in [(&f.name, "Nuit"), (&f.id, "nuit"), (&f.times, "02:30"), (&f.project, "/tmp/projet-fictif"), (&f.prompt, "Relis les tests.")] {
                input.update(cx, |s, cx| s.set_value(value.to_string(), window, cx));
            }
            p.submit(cx);
            assert!(p.error.is_none(), "{:?}", p.error);
            p.simulated.insert("nuit".into());
            p.history.insert("nuit".into());
            p.confirming = Some(Pending::Activate { id: "nuit".into(), revision: 1 });
            cx.notify();
        });
        cx.run_until_parked();
        panel.update_in(cx, |p, window, cx| {
            let rule = p.console.as_ref().unwrap().snapshot().rules.remove(0);
            assert_eq!(rule.state, RuleState::Draft);
            let lines = next_occurrences(&rule.latest().unwrap().spec, p.now_ms(), 3).unwrap();
            assert!(lines[1].note.as_deref().is_some_and(|n| n.contains("spring change")), "{lines:?}");
            p.act(cx, Action::Activate { id: "nuit".into(), seen_revision: 1 }, "ok".into());
            p.act(cx, Action::Pause { id: "nuit".into() }, "ok".into());
            let paused = p.console.as_ref().unwrap().snapshot().rules.remove(0);
            p.open_form(Some(&paused), window, cx);
            let f = p.form.as_ref().unwrap();
            f.times.update(cx, |s, cx| s.set_value("04:00".to_string(), window, cx));
            p.submit(cx);
            let edited = p.console.as_ref().unwrap().snapshot().rules.remove(0);
            assert_eq!(edited.versions.len(), 2);
            assert!(matches!(edited.state, RuleState::Paused { .. }), "l'édition ne lève pas la pause");
            assert!(p.message.as_deref().is_some_and(|m| m.contains("state is unchanged")));
            p.confirming = Some(Pending::Archive { id: "nuit".into() });
            cx.notify();
        });
        cx.run_until_parked();
        panel.update_in(cx, |p, _, cx| {
            p.act(cx, Action::Archive { id: "nuit".into() }, "ok".into());
            let legacy = migration_report(&demo_legacy_entries(), "Europe/Paris", &[]);
            let spec = legacy[0].spec.clone().unwrap();
            p.act(cx, Action::Migrate { id: "changelog-soir".into(), spec, legacy_id: "changelog-soir".into() }, "ok".into());
            let snap = p.console.as_ref().unwrap().snapshot();
            assert!(matches!(snap.rules[0].state, RuleState::Paused { reason: core::PauseReason::Migrated, .. }));
            assert!(matches!(snap.rules[1].state, RuleState::Archived { .. }));
            assert!(legacy[1].spec.is_err(), "le mode yolo n'est pas repris");
            cx.notify();
        });
        cx.run_until_parked();
        // Rendu en français : aucune panique, textes traduits.
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            panel.update(cx, |p, cx| {
                assert_eq!(p.capability(cx).admission, "Admission idempotente : fournie par le double de test seulement. Aucune exécution réelle ne part.");
                cx.notify();
            });
        });
        cx.run_until_parked();
        drop(tmp);
    }

    /// La page des réglages autour du panneau : sa touche Échap ramène à la page d'avant.
    struct Page(Entity<RulesPanel>, FocusHandle, usize);

    impl Render for Page {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .key_context("AgentsSettingsPanel")
                .track_focus(&self.1)
                .on_action(cx.listener(|this, _: &crate::screen::SettingsBack, _, _| this.2 += 1))
                .child(self.0.clone())
        }
    }

    /// « Nouvelle règle » au clavier : le nom d'abord ; Échap ferme le formulaire sans quitter la page ;
    /// enregistré, le bouton cliqué a disparu et le clavier revient à « Nouvelle règle ».
    #[gpui_kit::test]
    fn le_formulaire_garde_et_rend_le_clavier(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let store = crate::test_support::fresh(cx);
        cx.update(crate::screen::init);
        let tmp = tempfile::tempdir().unwrap();
        let profile = std::path::absolute(tmp.path().join("profil-fictif")).unwrap();
        let dir = tmp.path().join("profil-fictif.service").join("schedules");
        let clock = TestClock(std::rc::Rc::new(std::cell::Cell::new(1_806_058_800_000)));
        let scheduler = core::Scheduler::open(&dir, &profile, TestHost(profile.clone(), Vec::new()), clock, core::ServiceLimits::default()).unwrap();
        let (page, cx) = cx.add_window_view(|_, cx| {
            let panel = cx.new(|cx| RulesPanel::with_console(store.clone(), Box::new(scheduler), cx));
            Page(panel, cx.focus_handle(), 0)
        });
        let panel = page.read_with(cx, |p, _| p.0.clone());
        let draw = |cx: &mut gpui_kit::VisualTestContext| {
            for _ in 0..2 {
                cx.run_until_parked();
                cx.update(|w, cx| w.render_frame(cx));
            }
        };
        let press = |cx: &mut gpui_kit::VisualTestContext, key: &str| {
            cx.update(|w, cx| w.press(key, cx));
            draw(cx);
        };
        let back = |cx: &mut gpui_kit::VisualTestContext| cx.update(|w, cx| panel.read(cx).add_focus.is_focused(w));
        draw(cx);
        cx.update(|w, cx| w.click("rules-add", cx));
        draw(cx);
        cx.update(|w, cx| assert!(panel.read(cx).form.as_ref().unwrap().name.focus_handle(cx).is_focused(w)));
        press(cx, "escape");
        assert!(panel.read_with(cx, |p, _| p.form.is_none()) && back(cx));
        assert_eq!(page.read_with(cx, |p, _| p.2), 0, "Échap ferme le formulaire, pas la page");

        press(cx, "enter");
        panel.update_in(cx, |p, window, cx| {
            let f = p.form.as_ref().expect("Entrée rouvre le formulaire");
            for (input, value) in [(&f.name, "Nuit"), (&f.id, "nuit"), (&f.times, "02:30"), (&f.project, "/tmp/projet-fictif"), (&f.prompt, "Relis les tests.")] {
                input.update(cx, |s, cx| s.set_value(value.to_string(), window, cx));
            }
        });
        draw(cx);
        cx.update(|w, cx| w.click("rule-form-save", cx));
        draw(cx);
        assert_eq!(panel.read_with(cx, |p, _| p.error.clone()), None);
        assert!(panel.read_with(cx, |p, _| p.form.is_none()) && back(cx));
        drop(tmp);
    }
}
