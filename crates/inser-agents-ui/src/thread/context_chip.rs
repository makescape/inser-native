//! L'usage du contexte sous le champ (`thread/ContextChip.tsx`, AC-3.6, `context_usage`), en
//! pilule à anneau de progression comme celle du modèle BoardUI « ai-chat » : lu au
//! journal à l'ouverture d'une session au repos, puis à chaque fin de tour ; ni à chaque frappe ni
//! en boucle. Rien avant la fin du premier tour ; « — » pour un relevé tronqué. Le dernier relevé
//! est partagé entre fenêtres tant qu'il s'agit du même journal et de la même révision.
//!
//! La puce ouvre le panneau du contexte (US03, [`compact`]) : mesure et nature, réduction au
//! repos sur accord explicite, état en cours, résultat daté. Une réduction prouvée invalide le
//! relevé affiché : il est relu, et le pourcentage d'avant ne revient jamais comme actuel.

mod compact;

pub use compact::{CompactDialog, PanelAction, PanelView, panel_view};

use std::collections::HashMap;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Context, FocusHandle, Global, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div, px,
};
use inser_agents::store::compact::CompactOffer;
use inser_agents::harness::{JournalCall, JournalEvent, TaskState, TaskView, harness_client};
use inser_agents::store::{AgentsStore, catalog_key};
use inser_agents::thread::context_usage::{
    CapacitySource, ObservedContext, compaction_kinds, context_kinds, context_report, usage_detail, usage_percent,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::progress_ring;
use inser_ui::typography::Typography as _;

use super::composer::subchip;
use crate::theme::ThreadTheme;

/// Événements lus au plus : les plus récents suffisent au dernier relevé.
const READ_LIMIT: u32 = 64;

/// Seule une lecture du même journal peut être réutilisée après déplacement.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Scope {
    epoch: u64,
    bash: bool,
    revision: i64,
    engine: String,
    instance: String,
    /// Réductions prouvées : un relevé lu avant l'une d'elles est caduc.
    compactions: u64,
}

impl Scope {
    fn matches(&self, store: &AgentsStore, task: &TaskView) -> bool {
        self.epoch == store.epoch
            && self.bash == store.is_bash()
            && self.revision == store.transcript_revision(&task.task_id)
            && self.engine == task.engine
            && self.instance == task.instance
            && self.compactions == store.compaction_revision(&task.task_id)
    }
}

type Reading = (ObservedContext, Option<CapacitySource>);

struct Report {
    scope: Scope,
    reading: Reading,
    /// ID exact de la requête, distinct du modèle choisi pour le prochain message.
    model: Option<String>,
    /// L'heure du relevé au journal.
    at_ms: i64,
}

impl Report {
    fn read(scope: Scope, events: &[JournalEvent], held_model: Option<&str>) -> Option<Self> {
        // Le catalogue peut arriver après le journal. Ne garder ni les événements
        // ni un pourcentage calculé avec un autre modèle pendant ce délai.
        let report = context_report(events, &scope.engine, held_model)?;
        Some(Self { scope, reading: (report.reading, report.source), model: report.model.map(str::to_string), at_ms: report.ts_ms })
    }

    fn resolve(&self, store: &AgentsStore) -> Reading {
        let (ObservedContext::Usage(mut usage), None) = self.reading else { return self.reading };
        let Some(model) = &self.model else { return self.reading };
        let Scope { engine, instance, .. } = &self.scope;
        let api = store.engines.iter().any(|e| e.id == *engine && e.is_api());
        let target = (api && instance != engine).then_some(instance.as_str());
        let catalog = store.models.get(&catalog_key(engine, target));
        let window = catalog
            .and_then(|items| items.iter().find(|m| &m.id == model))
            .and_then(|m| m.context_window)
            .filter(|n| *n > 0);
        let Some(window) = window else { return self.reading };
        usage.total = Some(window);
        (ObservedContext::Usage(usage), Some(CapacitySource::Estimated))
    }
}

#[derive(Default)]
struct Seen(HashMap<String, Report>);
impl Global for Seen {}

/// Teinte de la puce (arc et texte) : celle du rang, puis l'avertissement et le danger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChipTone {
    Normal,
    Warning,
    Danger,
}

/// Ce que montre la puce : texte, nom accessible / info-bulle, teinte, et la part de l'anneau
/// (0 à 1 ; `None` : la piste seule, capacité inconnue ou relevé tronqué).
#[derive(Debug, Clone, PartialEq)]
pub struct ChipView {
    pub text: String,
    pub title: String,
    pub tone: ChipTone,
    pub part: Option<f32>,
}

/// La puce pour un relevé (pur).
pub fn chip_view(observed: ObservedContext) -> ChipView {
    match observed {
        ObservedContext::Compacted => ChipView {
            text: "—".into(),
            title: tr(
                "Session context: reduced, no measurement since.",
                "Contexte de la session : réduit, aucune mesure depuis.",
            ).into(),
            tone: ChipTone::Normal,
            part: None,
        },
        ObservedContext::Truncated => ChipView {
            text: "—".into(),
            title: tr(
                "Session context: the harness truncated its latest reading. No figures available.",
                "Contexte de la session : le dernier relevé du harness est tronqué, pas de chiffre.",
            ).into(),
            tone: ChipTone::Normal,
            part: None,
        },
        ObservedContext::Usage(usage) => {
            let percent = usage_percent(usage);
            let detail = usage_detail(usage);
            let tone = match percent {
                Some(p) if p >= 90 => ChipTone::Danger,
                Some(p) if p >= 75 => ChipTone::Warning,
                _ => ChipTone::Normal,
            };
            // Un début de conversation pèse moins d'un demi pour cent : pas « 0 % ».
            let text = match percent {
                None => detail.clone(),
                Some(0) => tr("< 1%", "< 1 %").into(),
                Some(p) => tr_format!("{p}%", "{p} %"),
            };
            // L'arc suit la part exacte : « < 1 % » laisse un point, pas une piste vide.
            let part = usage.total.filter(|t| *t > 0).map(|t| (usage.used as f64 / t as f64).min(1.0) as f32);
            ChipView { text, title: tr_format!("Session context: {detail}", "Contexte de la session : {detail}"), tone, part }
        }
    }
}

/// La puce d'usage du contexte de la session `task_id`.
pub struct ContextChip {
    task_id: String,
    reading: Option<Reading>,
    /// L'heure du relevé affiché.
    reading_at: Option<i64>,
    last: Option<(Scope, bool)>,
    /// Le panneau du contexte est ouvert.
    open: bool,
    focus: FocusHandle,
    /// Les notes reçues, lues à l'ouverture du panneau, et sans attendre quand rien d'autre ne
    /// montrerait la puce.
    notes: Option<Vec<inser_agents::settings::memory::Received>>,
    /// La dernière lecture des notes a échoué : le panneau le dit, au lieu d'un historique ancien ou vide.
    unread: bool,
    /// Cette session a reçu une note, qu'on sache encore lire laquelle ou non.
    received: bool,
    /// Les notes donnaient quelque chose à dire à la dernière lecture du store.
    noted: bool,
    _store: Subscription,
    _read: Option<Task<()>>,
    _notes: Option<Task<()>>,
}

impl ContextChip {
    pub fn session_model(&self, store: &AgentsStore, cx: &gpui_kit::App) -> Option<String> {
        let task = store.tasks.get(&self.task_id)?;
        let report = cx.try_global::<Seen>()?.0.get(&self.task_id)?;
        report.scope.matches(store, task).then(|| report.model.clone()).flatten()
    }

    /// La fiche reprend le relevé du compositeur sans interroger le journal une seconde fois.
    pub fn view(&self) -> Option<ChipView> {
        self.reading.map(reading_view)
    }

    pub fn new(task_id: impl Into<String>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let mut this = Self {
            task_id: task_id.into(), reading: None, reading_at: None, last: None, open: false,
            focus: cx.focus_handle().tab_stop(true),
            notes: None,
            unread: false,
            received: false,
            noted: false,
            _notes: None,
            // Le panneau suit l'état de la réduction, commun aux fenêtres.
            _store: cx.observe(&store, |this, store, cx| {
                this.sync(cx);
                let noted = this.notes_matter(store.read(cx));
                if std::mem::replace(&mut this.noted, noted) != noted || this.open {
                    cx.notify();
                }
            }),
            _read: None,
        };
        this.sync(cx);
        this
    }

    fn display(&mut self, value: Option<(Reading, i64)>, cx: &mut Context<Self>) {
        let (reading, at) = (value.map(|v| v.0), value.map(|v| v.1));
        if self.reading != reading || self.reading_at != at {
            self.reading = reading;
            self.reading_at = at;
            cx.notify();
        }
    }

    /// Ouvre le panneau du contexte (clic, Entrée ou Espace sur la puce).
    pub fn open_panel(&mut self, cx: &mut Context<Self>) {
        self.open = true;
        self.read_notes(cx);
        cx.notify();
    }

    /// Une lecture à part : mêlées aux mesures, les remises prendraient leur place dans la page lue.
    fn read_notes(&mut self, cx: &mut Context<Self>) {
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        // Ce qui est affiché est d'avant cette lecture.
        (self.notes, self._notes, self.unread) = (None, None, false);
        if !s.memory_offered() || !s.harness_offers("harness_journal") || !s.session_connected(&self.task_id) {
            return;
        }
        let (bash, epoch) = (s.is_bash(), s.epoch);
        store.update(cx, |s, cx| s.load_memory(false, cx)).detach();
        let client = harness_client(cx);
        let params = JournalCall { limit: READ_LIMIT, kinds: Some(vec!["memory.given".into()]), task_id: Some(self.task_id.clone()), ..Default::default() };
        let call = if bash { client.bash_journal(params) } else { client.journal(params) };
        self._notes = Some(cx.spawn(async move |this, cx| {
            let read = call.await;
            let _ = this.update(cx, |this, cx| {
                if store.read(cx).epoch != epoch {
                    return;
                }
                this.unread = read.is_err();
                if let Ok(events) = read {
                    let full = events.len() >= READ_LIMIT as usize;
                    let own: Vec<_> = events.into_iter().filter(|e| e.task_id == this.task_id).collect();
                    let mut notes = inser_agents::settings::memory::received(&own);
                    if full && !notes.is_empty() {
                        // Des remises plus anciennes n'ont pas été lues.
                        notes.push(inser_agents::settings::memory::Received { cut: true, ..Default::default() });
                    }
                    this.received = !notes.is_empty();
                    this.notes = Some(notes);
                }
                cx.notify();
            });
        }));
    }

    /// Un bouton du panneau : seul « Réduire le contexte » fait partir une demande.
    fn act(&mut self, action: PanelAction, window: &mut Window, cx: &mut Context<Self>) {
        let store = AgentsStore::global(cx);
        let id = self.task_id.clone();
        match action {
            PanelAction::Confirm => {
                // Refusée (l'état a changé), le panneau montre la raison relue au store.
                let _ = store.update(cx, |s, cx| s.request_compaction(&id, cx));
            }
            PanelAction::Recheck => store.update(cx, |s, cx| s.recheck_compaction(&id, cx)).detach(),
            PanelAction::Dismiss => store.update(cx, |s, cx| s.dismiss_compaction(&id, cx)),
            PanelAction::Cancel => {
                self.open = false;
                window.focus(&self.focus, cx);
            }
        }
        cx.notify();
    }

    /// Une lecture à l'ouverture (session au repos) et une à chaque fin de tour.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        let Some(task) = s.tasks.get(&self.task_id).filter(|t| {
            !t.engine.is_empty() && s.session_connected(&self.task_id) && s.harness_offers("harness_journal")
        }) else {
            self.last = None;
            self._read = None;
            (self.notes, self._notes) = (None, None);
            (self.unread, self.received) = (false, false);
            self.display(None, cx);
            return;
        };
        let turning = matches!(task.state, TaskState::Starting | TaskState::Running);
        // Une réduction en vol : le journal est relu à sa fin (`compactions` change alors).
        let turning = turning || s.compaction_in_flight(&self.task_id);
        let reading = cx.try_global::<Seen>().and_then(|seen| seen.0.get(&self.task_id))
            .filter(|report| report.scope.matches(s, task)).map(|report| (report.resolve(s), report.at_ms));
        let same = self.last.as_ref().is_some_and(|(key, busy)| *busy == turning && key.matches(s, task));
        let bash = s.is_bash();
        let pending = s.compaction(&self.task_id).filter(|a| !bash && a.awaits_sample()).map(|a| a.attempt);
        let latest = (!same).then(|| Scope {
            epoch: s.epoch, bash, revision: s.transcript_revision(&self.task_id),
            engine: task.engine.clone(), instance: task.instance.clone(),
            compactions: s.compaction_revision(&self.task_id),
        });
        self.display(reading, cx);
        let Some(scope) = latest else { return };
        self.last = Some((scope.clone(), turning));
        self._read = None;
        if turning {
            return;
        }
        // Le tour qui finit a pu recevoir une note : le panneau ouvert la montre.
        if self.open {
            self.read_notes(cx);
        }
        let client = harness_client(cx);
        let params = JournalCall {
            limit: READ_LIMIT,
            kinds: Some(if pending.is_some() { compaction_kinds(&scope.engine) } else { context_kinds(&scope.engine) }),
            task_id: Some(self.task_id.clone()),
            ..Default::default()
        };
        let call = if bash { client.bash_journal(params) } else { client.journal(params) };
        self._read = Some(cx.spawn(async move |this, cx| {
            let mut result = call.await;
            let _ = this.update(cx, |this, cx| {
                let s = store.read(cx);
                let id = &this.task_id;
                if !s.session_connected(id) || !s.tasks.get(id).is_some_and(|task| scope.matches(s, task)) {
                    return;
                }
                let model = s.meta.get(id).and_then(|m| m.choice_for(&scope.engine).model);
                if let Ok(events) = &mut result {
                    events.retain(|e| e.task_id == *id);
                }
                // Un ancien daemon ou une lecture en échec ne valide pas
                // le relevé précédent pour le tour qui vient de se terminer.
                let report = result.as_ref().ok().and_then(|events| Report::read(scope, events, model.as_deref()));
                let reading = report.as_ref().map(|report| (report.resolve(s), report.at_ms));
                let seen = &mut cx.default_global::<Seen>().0;
                if let Some(report) = report {
                    seen.insert(id.clone(), report);
                } else {
                    seen.remove(id);
                }
                if let (Some(attempt), Ok(events)) = (pending, &result) {
                    store.update(cx, |s, cx| s.observe_compaction_measurements(id, attempt, events, cx));
                }
                this.display(reading, cx);
                // Un moteur sans mesure : la puce ne paraît que pour les notes que la session a reçues.
                if reading.is_none() {
                    this.read_notes(cx);
                }
            });
        }));
    }

    /// Une note existe, ou cette session en a reçu une, oubliée depuis peut-être.
    fn notes_matter(&self, store: &AgentsStore) -> bool {
        store.memory.serves() || self.received
    }
}

fn reading_view((observed, source): Reading) -> ChipView {
    let mut view = chip_view(observed);
    if source == Some(CapacitySource::Estimated) {
        view.text = format!("≈ {}", view.text);
        view.title.push_str(tr(" · Estimated model capacity", " · Capacité estimée du modèle"));
    } else if matches!(observed, ObservedContext::Usage(usage) if usage.total.is_none()) {
        view.title.push_str(tr(" · Capacity unknown", " · Capacité inconnue"));
    }
    view
}

/// La puce quand rien n'est mesuré mais qu'une réduction est possible ou suivie.
fn unmeasured_view() -> ChipView {
    ChipView {
        text: "—".into(),
        title: tr("Session context: unavailable, no measurement yet.", "Contexte de la session : indisponible, aucune mesure pour l’instant.").into(),
        tone: ChipTone::Normal,
        part: None,
    }
}

/// Ce que la puce dit de la réduction, à la suite de la mesure (texte, nom accessible).
fn with_compaction(mut view: ChipView, store: &AgentsStore, task_id: &str) -> ChipView {
    if store.compaction_in_flight(task_id) {
        view.text = tr("Reducing…", "Réduction…").into();
        view.title.push_str(tr(" · Reducing the context…", " · Réduction du contexte en cours…"));
    } else if store.compaction_offer(task_id) == CompactOffer::Ready {
        view.title.push_str(tr(" · Open to reduce the context", " · Ouvrir pour réduire le contexte"));
    } else if store.compaction_restriction(task_id).is_some() {
        view.title.push_str(tr(" · Manual reduction unavailable. Open for details.", " · Réduction manuelle indisponible. Ouvre pour le détail."));
    } else {
        view.title.push_str(tr(" · Open for details", " · Ouvrir pour le détail"));
    }
    view
}

impl Render for ContextChip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        // Rien avant la fin du premier tour, sauf une réduction possible ou suivie.
        let tracked = s.compaction(&self.task_id).is_some() || s.compaction_offer(&self.task_id) == CompactOffer::Ready
            || s.compaction_restriction(&self.task_id).is_some()
            // Le panneau dit aussi quelles notes la session a reçues : un moteur sans mesure le garde,
            // dès qu'il y a une note à dire.
            || (self.notes_matter(s) && s.tasks.get(&self.task_id).is_some_and(|t| !t.engine.is_empty()));
        let Some(view) = self.view().or_else(|| tracked.then(unmeasured_view)) else {
            self.open = false;
            return div().into_any_element();
        };
        let view = with_compaction(view, s, &self.task_id);
        let panel = self.open.then(|| {
            let zone = inser_agents::zone::LocalZone;
            let mut view = panel_view(s, &self.task_id, self.reading.map(|r| (r, self.reading_at)), &zone);
            // Rien à dire sur une machine où les notes n'ont jamais servi.
            let used = self.notes_matter(s);
            view.notes = self.notes.as_ref().filter(|_| used).map(|notes| {
                inser_agents::settings::memory::received_lines(notes, |id| s.memory.note(id).map(|(_, note)| (note.version, note.text.clone())))
            });
            if self.unread && used {
                view.notes = Some(vec![tr("Could not be read. Open again to retry.", "Lecture impossible. Rouvre pour réessayer.").into()]);
            }
            view
        });
        let th = ThreadTheme::get(cx);
        let color = match view.tone {
            ChipTone::Normal => th.panel_muted,
            ChipTone::Warning => th.warning_fg,
            ChipTone::Danger => th.destructive,
        };
        let tip: SharedString = view.title.into();
        let this = cx.entity();
        let _ = window;
        // La jauge de l'onglet d'état du « Composer Panel » : sans fond, un anneau de 16 px et le
        // pourcentage, dans la même teinte (13 / 18 px medium hérité de l'onglet).
        subchip("context-chip", &th)
            .flex_shrink(1.)
            .min_w_0()
            .h(th.rem(1.625))
            .gap(px(4.0))
            .pl(px(6.0))
            .pr(px(8.0))
            .rounded_full()
            .text_color(color)
            .tabular_nums()
            .cursor_pointer()
            .role(gpui_kit::Role::Button)
            .aria_label(tip.clone())
            .track_focus(&self.focus)
            .focus_visible(|d| d.border_1().border_color(th.ring))
            .on_click(cx.listener(|this, _, _, cx| this.open_panel(cx)))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if !this.open && matches!(e.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    this.open_panel(cx);
                }
            }))
            .tooltip(move |window, cx| inser_ui::primitives::tooltip(tip.clone(), window, cx))
            .child(
                div().relative().flex_none().size(th.rem(1.0)).child(progress_ring(
                    view.part.unwrap_or(0.0),
                    th.rem(2.0 / 16.0),
                    true,
                    color,
                    th.input,
                )),
            )
            .child(div().min_w_0().truncate().child(view.text))
            .when_some(panel, |d, panel| {
                d.child(CompactDialog::new("context-compact-dialog", panel, move |action, w, cx| {
                    this.update(cx, |chip, cx| chip.act(action, w, cx));
                }))
            })
            .test_support()
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::ModelInfo;
    use inser_agents::thread::context_usage::ContextUsage;
    use serde_json::json;

    fn usage(used: u64, total: Option<u64>) -> ObservedContext {
        ObservedContext::Usage(ContextUsage { used, total })
    }

    fn scope(engine: &str, instance: &str) -> Scope {
        Scope { epoch: 42, bash: engine == "claude-bash", revision: 0, engine: engine.into(), instance: instance.into(), compactions: 0 }
    }

    fn event(kind: &str, payload: serde_json::Value) -> JournalEvent {
        serde_json::from_value(json!({
            "seq":1, "tsMs":0, "taskId":"desk-1", "turn":1, "kind":kind, "payload":payload
        })).unwrap()
    }

    fn model(id: &str, limit: u64) -> ModelInfo {
        serde_json::from_value(json!({"id":id, "name":id, "contextWindow":limit})).unwrap()
    }

    #[test]
    fn le_modele_de_la_mesure_directe_prime_sur_le_choix_retenu() {
        let events = [
            event("engine.claude.context", json!({"model":"worker", "parent":"sub", "usedTokens":1})),
            event("engine.claude.context", json!({"model":"primary", "usedTokens":12, "maxTokens":100})),
        ];
        let report = Report::read(scope("claude-bash", ""), &events, Some("held")).unwrap();
        assert_eq!(report.model.as_deref(), Some("primary"));
        assert_eq!(report.reading, (usage(12, Some(100)), Some(CapacitySource::Measured)));
        let cut = event("engine.claude.context", json!({"truncated":"…"}));
        let report = Report::read(scope("claude-bash", ""), &[cut], Some("held")).unwrap();
        assert_eq!(report.model, None);
        assert_eq!(report.reading, (ObservedContext::Truncated, None));
    }

    #[test]
    fn le_catalogue_tardif_doit_correspondre_a_la_requete_et_a_son_instance() {
        use inser_core::i18n::{Language, with_language};
        let mut store = AgentsStore::empty();
        store.engines.push(serde_json::from_value(json!({
            "id":"grok", "name":"Grok", "logo":"", "provider":"xai", "providerName":"xAI",
            "accounts":false, "api":true, "isolation":"kernel"
        })).unwrap());
        let request = event("engine.grok.usage", json!({
            "usage": {"model":"grok-target", "requestTokens":7038, "totalTokens":15}
        }));
        let report = Report::read(scope("grok", "pro"), &[request], Some("other")).unwrap();
        store.models.insert("grok".into(), vec![model("grok-target", 10_000)]);
        store.models.insert("grok@pro".into(), vec![model("other", 60_000)]);
        let unknown = reading_view(report.resolve(&store));
        assert_eq!(unknown.text, "7,038 tokens");
        assert!(unknown.title.ends_with("Capacity unknown"));
        store.models.insert("grok@pro".into(), vec![model("grok-target", 256_000)]);
        let resolved = report.resolve(&store);
        assert_eq!(resolved, (usage(7038, Some(256_000)), Some(CapacitySource::Estimated)));
        assert_eq!(reading_view(resolved).text, "≈ 3%");
        with_language(Language::French, || {
            let view = reading_view(resolved);
            assert_eq!(view.text, "≈ 3 %");
            assert!(view.title.ends_with("Capacité estimée du modèle"));
        });
    }

    #[test]
    fn une_session_deplacee_ne_reutilise_que_sa_propre_mesure() {
        let mut store = AgentsStore::empty();
        store.epoch = 42;
        store.bash = true;
        let task: TaskView = serde_json::from_value(json!({
            "taskId":"desk-1", "engine":"claude-bash", "instance":"claude-bash", "repo":"repo", "state":"idle"
        })).unwrap();
        let measured = event("engine.claude.context", json!({"usedTokens":258, "maxTokens":4096}));
        let report = Report::read(scope("claude-bash", "claude-bash"), &[measured], Some("fake")).unwrap();
        store.models.insert("claude-bash".into(), vec![model("fake", 150_000)]);
        assert_eq!(report.resolve(&store), (usage(258, Some(4096)), Some(CapacitySource::Measured)));
        assert_eq!(reading_view(report.resolve(&store)).text, "6%");
        assert!(report.scope.matches(&store, &task));
        assert!(!Scope { revision: 1, ..report.scope.clone() }.matches(&store, &task));
        assert!(!scope("claude", "claude-bash").matches(&store, &task));
        assert!(!scope("claude-bash", "another").matches(&store, &task));
        store.epoch += 1;
        assert!(!report.scope.matches(&store, &task));
    }

    // T015 · Une réduction prouvée rend caduc le relevé gardé ; sans nouvelle mesure, « — » et
    // la raison ; pendant la réduction, la puce le dit ; en anglais puis en français.
    #[test]
    fn une_reduction_invalide_le_releve_et_la_puce_dit_son_etat() {
        use inser_agents::store::compact::{CompactAttempt, CompactPhase};
        use inser_core::i18n::{Language, with_language};
        let mut store = AgentsStore::empty();
        store.epoch = 42;
        let task: TaskView = serde_json::from_value(json!({
            "taskId":"desk-1", "engine":"claude", "instance":"claude", "repo":"repo", "state":"idle"
        })).unwrap();
        let measured = event("engine.claude.context", json!({"usedTokens":900, "maxTokens":1000}));
        let report = Report::read(scope("claude", "claude"), &[measured], None).unwrap();
        assert!(report.scope.matches(&store, &task));
        store.compaction.revisions.insert("desk-1".into(), 1);
        assert!(!report.scope.matches(&store, &task), "relevé d'avant la réduction : relu");
        let marked = event("engine.claude.context_compacted", json!({}));
        let after = Report::read(scope("claude", "claude"), &[marked], None).unwrap();
        assert_eq!(after.reading, (ObservedContext::Compacted, None));
        let view = reading_view(after.reading);
        assert_eq!((view.text.as_str(), view.part), ("—", None));
        assert!(view.title.contains("no measurement since"));
        store.compaction.attempts.insert("desk-1".into(), CompactAttempt {
            attempt: 1, engine: "claude".into(), instance: "claude".into(), requested_at: 0, reference_seq: 0, before: None, answer: None,
            phase: CompactPhase::Sending,
        });
        let chip = with_compaction(chip_view(usage(900, Some(1000))), &store, "desk-1");
        assert_eq!(chip.text, "Reducing…");
        assert!(chip.title.ends_with("Reducing the context…"));
        with_language(Language::French, || {
            assert_eq!(with_compaction(chip_view(usage(900, Some(1000))), &store, "desk-1").text, "Réduction…");
            assert!(chip_view(ObservedContext::Compacted).title.contains("aucune mesure depuis"));
        });
        store.compaction.attempts.clear();
        let idle = with_compaction(chip_view(usage(900, Some(1000))), &store, "desk-1");
        assert_eq!(idle.text, "90%");
        assert!(idle.title.ends_with("Open for details"), "{}", idle.title);
    }

    #[test]
    fn le_pourcentage_et_l_aide_suivent_la_langue() {
        use inser_core::i18n::{Language, with_language};
        assert_eq!(chip_view(usage(1, Some(1000))).text, "< 1%");
        with_language(Language::French, || {
            assert_eq!(chip_view(usage(1, Some(1000))).text, "< 1 %");
            let view = chip_view(usage(3, Some(4)));
            assert_eq!(view.text, "75 %");
            assert!(view.title.starts_with("Contexte de la session : "));
            assert_eq!(view.tone, ChipTone::Warning);
        });
    }

    /// Allumée par défaut, la mémoire de presque tous est vide : un moteur sans mesure n'a alors aucune
    /// puce. Elle paraît dès qu'une note existe, ou que la session en a reçu une, oubliée depuis.
    #[gpui_kit::test]
    fn la_puce_attend_une_note(cx: &mut gpui_kit::TestAppContext) {
        use futures::FutureExt as _;
        use gpui_kit::AppContext as _;
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::harness::mock::{MockHarness, MockOptions};
        use inser_agents::harness::{HarnessClient, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use std::sync::Arc;
        for (kept, received, enabled, wanted) in [(false, false, true, false), (true, false, true, true), (false, true, true, true), (true, false, false, false)] {
            let mock = MockHarness::new(MockOptions::instant());
            let note = json!({"id": "m1", "version": 1, "text": "Un fait", "state": "active", "origin": {"agent": false, "sources": [], "sourcesKnown": true},
                "createdMs": 0, "untilMs": 0});
            let notes = if kept { vec![note] } else { vec![] };
            let view = json!({"enabled": enabled, "unreadable": [], "scopes": [{"scope": "user", "present": true, "used": 0, "limit": 2048, "notes": notes}]});
            mock.set_override("harness_memory", Some(Arc::new(move |_, _| {
                let view = view.clone();
                async move { Ok(view) }.boxed()
            })));
            mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
                let asked = params["kinds"].as_array().is_some_and(|kinds| kinds.iter().any(|kind| kind == "memory.given"));
                let given = json!({"seq": 3, "tsMs": 1, "taskId": "session", "turn": 1, "kind": "memory.given",
                    "payload": {"added": ["m1"], "withdrawn": [], "notes": [{"id": "m1", "version": 1}]}});
                let events = if asked && received { json!([given]) } else { json!([]) };
                async move { Ok(events) }.boxed()
            })));
            cx.update(|cx| {
                gpui_kit::init(cx);
                inser_ui::appearance::init(None, None, cx);
                set_storage(cx, Storage::memory());
                crate::init(cx);
                set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
                let store = cx.new(|_| {
                    let mut s = AgentsStore::empty();
                    let task: TaskView = serde_json::from_value(json!({"taskId": "session", "engine": "grok", "instance": "grok", "repo": "/r", "state": "idle"})).unwrap();
                    s.tasks.insert("session".into(), task);
                    (s.connected, s.link) = (true, inser_agents::store::HarnessLink::Ready);
                    s.harness_methods = Some(["harness_journal", "harness_memory"].map(String::from).into_iter().collect());
                    s
                });
                AgentsStore::set_global(cx, store);
            });
            let (_, cx) = cx.add_window_view(|window, cx| ContextChip::new("session", window, cx));
            cx.run_until_parked();
            cx.update(|w, cx| {
                w.render_frame(cx);
                assert_eq!(w.try_find("context-chip").is_some(), wanted, "gardée {kept}, reçue {received}, allumée {enabled}");
            });
        }
    }

    /// Une remise de plus, puis une lecture en échec : le panneau ne montre ni l'ancienne liste, ni une
    /// liste vide.
    #[gpui_kit::test]
    fn des_notes_illisibles_ne_passent_pas_pour_les_anciennes(cx: &mut gpui_kit::TestAppContext) {
        use futures::FutureExt as _;
        use gpui_kit::AppContext as _;
        use inser_agents::harness::mock::{MockHarness, MockOptions};
        use inser_agents::harness::{HarnessClient, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use std::sync::Arc;
        let mock = MockHarness::new(MockOptions::instant());
        let given = json!([{"seq": 3, "tsMs": 1, "taskId": "session", "turn": 1, "kind": "memory.given",
            "payload": {"added": ["m1"], "withdrawn": [], "notes": [{"id": "m1", "version": 1}]}}]);
        let journal = |answer: Result<serde_json::Value, String>| {
            mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
                let asked = params["kinds"].as_array().is_some_and(|kinds| kinds.iter().any(|kind| kind == "memory.given"));
                let answer = if asked { answer.clone() } else { Ok(json!([])) };
                async move { answer }.boxed()
            })));
        };
        journal(Ok(given.clone()));
        cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            crate::init(cx);
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                let task: TaskView = serde_json::from_value(json!({"taskId": "session", "engine": "grok", "instance": "grok", "repo": "/r", "state": "idle"})).unwrap();
                s.tasks.insert("session".into(), task);
                (s.connected, s.link) = (true, inser_agents::store::HarnessLink::Ready);
                s.harness_methods = Some(["harness_journal", "harness_memory"].map(String::from).into_iter().collect());
                s
            });
            AgentsStore::set_global(cx, store);
        });
        let (chip, cx) = cx.add_window_view(|window, cx| ContextChip::new("session", window, cx));
        cx.run_until_parked();
        let read = |cx: &mut gpui_kit::VisualTestContext| {
            chip.update(cx, |chip, cx| chip.open_panel(cx));
            cx.run_until_parked();
            chip.update(cx, |chip, cx| {
                let store = AgentsStore::global(cx);
                (chip.notes.as_ref().map(Vec::len), chip.unread, chip.notes_matter(store.read(cx)))
            })
        };
        assert_eq!(read(cx), (Some(1), false, true));
        journal(Err("journal illisible".into()));
        assert_eq!(read(cx), (None, true, true), "la puce reste, l'ancienne liste non");
        journal(Ok(given.clone()));
        assert_eq!(read(cx), (Some(1), false, true));
        // Une longue remise se lit en entier ; coupée par un Kernel plus ancien, ou suivie de remises non
        // lues, la liste le dit.
        let lines = |chip: &gpui_kit::Entity<ContextChip>, cx: &mut gpui_kit::VisualTestContext| {
            chip.read_with(cx, |chip, _| inser_agents::settings::memory::received_lines(chip.notes.as_deref().unwrap(), |_| None))
        };
        let one = |payload: serde_json::Value| json!({"seq": 3, "tsMs": 1, "taskId": "session", "turn": 1, "kind": "memory.given", "payload": payload});
        let ids: Vec<String> = (0..300).map(|n| format!("m{n:016x}")).collect();
        journal(Ok(json!([one(json!({"added": ids, "withdrawn": [], "notes": []}))])));
        read(cx);
        let said = lines(&chip, cx);
        assert!(said.len() == 300 && !said.iter().any(|line| line.contains("incomplete")), "{} lignes", said.len());
        journal(Ok(json!([one(json!({"truncated": "{\"added\":[\"m0"}))])));
        assert_eq!(read(cx), (Some(1), false, true));
        assert!(lines(&chip, cx)[0].contains("incomplete"));
        journal(Ok(json!(vec![given[0].clone(); READ_LIMIT as usize])));
        read(cx);
        assert!(lines(&chip, cx).last().unwrap().starts_with("Earlier · incomplete"));
    }

    /// « affiche le pourcentage, < 1 % au début, — pour un relevé tronqué »
    #[test]
    fn puce_du_contexte() {
        let truncated = chip_view(ObservedContext::Truncated);
        assert_eq!((truncated.text.as_str(), truncated.part), ("—", None));
        let warning = chip_view(usage(160_000, Some(200_000)));
        assert_eq!((warning.text.as_str(), warning.tone), ("80%", ChipTone::Warning));
        assert_eq!(chip_view(usage(190_000, Some(200_000))).tone, ChipTone::Danger);
        // Capacité inconnue : les tokens en clair, la piste seule.
        let unknown = chip_view(usage(1200, None));
        assert!(unknown.title.starts_with("Session context: "));
        assert_eq!((unknown.tone, unknown.part), (ChipTone::Normal, None));
    }

    /// « le pourcentage arrondi et l'anneau, bornés à 0 et 100 % »
    #[test]
    fn anneau_et_bornes() {
        // 57,1 % : arrondi dans le texte, part exacte dans l'anneau.
        let v = chip_view(usage(114_200, Some(200_000)));
        assert_eq!((v.text.as_str(), v.tone), ("57%", ChipTone::Normal));
        assert_eq!(v.part, Some(0.571));
        assert_eq!(chip_view(usage(149_000, Some(200_000))).text, "75%");
        assert_eq!(chip_view(usage(149_000, Some(200_000))).tone, ChipTone::Warning);
        // 0 : « < 1 % » et une piste vide ; un début de conversation laisse un point.
        let empty = chip_view(usage(0, Some(200_000)));
        assert_eq!((empty.text.as_str(), empty.part), ("< 1%", Some(0.0)));
        let start = chip_view(usage(10, Some(200_000)));
        assert_eq!(start.text, "< 1%");
        assert!(start.part.is_some_and(|p| p > 0.0 && p < 0.01));
        // Plein, puis au-delà : 100 %, anneau fermé, danger.
        let full = chip_view(usage(200_000, Some(200_000)));
        assert_eq!((full.text.as_str(), full.part, full.tone), ("100%", Some(1.0), ChipTone::Danger));
        let over = chip_view(usage(250_000, Some(200_000)));
        assert_eq!((over.text.as_str(), over.part), ("100%", Some(1.0)));
        // Capacité nulle : rien d'inventé, ni pourcentage ni arc.
        assert_eq!(chip_view(usage(5, Some(0))).part, None);
    }
}
