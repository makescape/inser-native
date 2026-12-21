//! Consommation d'inser (shell/AppUsage.tsx, shell/usageFormat.ts) : CPU et RAM d'inser et de
//! tous ses descendants.
//!
//! - [`UsageMonitor`] : le relevé, un seul pour toute l'application (bouton, page Performance),
//!   toutes les 2 s, chaque seconde tant qu'une vue le demande en temps réel ([`UsageMonitor::set_live`]),
//!   suspendu quand aucune fenêtre n'est visible ; il garde les deux dernières minutes.
//! - [`AppUsage`] : l'icône « performance », son infobulle donne le total et la répartition ; un
//!   clic peut ouvrir la page Performance ([`AppUsage::opens`]).

use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, Global, InteractiveElement, IntoElement, ParentElement, Render, Role,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, div, px,
};
use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;
use inser_core::usage::{Group, Part, Usage};
use inser_ui::TokensExt;
use inser_ui::primitives::Lucide;

const PERIOD: Duration = Duration::from_secs(2);
/// Temps réel (page Performance ouverte).
const LIVE_PERIOD: Duration = Duration::from_secs(1);
/// Relevé en échec : on se tait et on réessaie plus tard.
const RETRY: Duration = Duration::from_secs(30);
/// L'historique gardé, celui des graphiques.
pub const HISTORY: Duration = Duration::from_secs(120);

const MIB: f64 = 1024.0 * 1024.0;

/// Une décimale sous 10, aucune au-delà : trois caractères au plus, largeur stable.
fn short(value: f64) -> String {
    let tenth = (value * 10.0).round() / 10.0;
    if tenth >= 10.0 {
        return format!("{}", value.round() as i64);
    }
    let text = format!("{tenth:.1}");
    if is_fr() { text.replace('.', ",") } else { text }
}

/// Pourcentage CPU sans son unité : « 3,2 », « 12 », « — » sans relevé.
pub fn cpu_value(cpu: Option<f64>) -> String {
    cpu.map(short).unwrap_or_else(|| "—".into())
}

/// Mémoire en Mo jusqu'à 999, puis en Go : `("412", "Mo")`, `("1,2", "Go")`.
pub fn memory_value(bytes: u64) -> (String, &'static str) {
    let mo = (bytes as f64 / MIB).round();
    if mo < 1000.0 { (format!("{mo}"), tr("MB", "Mo")) } else { (short(bytes as f64 / (1024.0 * MIB)), tr("GB", "Go")) }
}

/// « 3,2 % », « — » sans relevé.
pub fn cpu_label(cpu: Option<f64>) -> String {
    match cpu {
        None => "—".into(),
        Some(_) => tr_format!("{}%", "{} %", cpu_value(cpu)),
    }
}

/// « 412 Mo », « 1,2 Go ».
pub fn memory_label(bytes: u64) -> String {
    let (v, u) = memory_value(bytes);
    format!("{v} {u}")
}

fn cpu_text(cpu: Option<f64>) -> String {
    format!("CPU {}", cpu_label(cpu))
}

fn memory_text(bytes: u64) -> String {
    format!("RAM {}", memory_label(bytes))
}

/// Le nom d'un groupe de processus.
pub fn group_label(group: Group) -> &'static str {
    match group {
        Group::App => "Application (Inser)",
        Group::Harness => tr("Harness and agents", "Harness et agents"),
        Group::Other => tr("Other (terminals and tools)", "Autres (terminaux, outils)"),
    }
}

/// Les groupes d'un relevé, dans l'ordre d'affichage.
pub fn groups(usage: &Usage) -> [(Group, &Part); 3] {
    [(Group::App, &usage.app), (Group::Harness, &usage.harness), (Group::Other, &usage.other)]
}

/// Nom accessible : « Consommation d'inser : CPU 3,2 %, RAM 412 Mo ».
pub fn usage_summary(total: &Part) -> String {
    tr_format!("Inser usage: {}, {}", "Consommation d'Inser : {}, {}", cpu_text(total.cpu), memory_text(total.memory))
}

fn process_count(n: usize) -> String {
    if n == 1 { tr("1 process", "1 processus").into() } else { tr_format!("{n} processes", "{n} processus") }
}

/// Infobulle : le total et le nombre de processus, puis chaque groupe présent.
pub fn usage_detail(usage: &Usage) -> String {
    let mut lines = vec![format!("{} ({})", usage_summary(&usage.total), process_count(usage.total.processes))];
    for (group, part) in groups(usage) {
        if part.processes == 0 {
            continue;
        }
        let label = group_label(group);
        lines.push(tr_format!(
            "{label}: {} · {} · {}", "{label} : {} · {} · {}",
            cpu_text(part.cpu), memory_text(part.memory), process_count(part.processes)
        ));
    }
    lines.join("\n")
}

/// Un point de l'historique : le total d'un relevé.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub at: Instant,
    pub cpu: Option<f64>,
    pub memory: u64,
}

/// L'historique en `count` créneaux égaux sur `span`, du plus ancien à `now` : le dernier relevé
/// de chaque créneau, `None` pour un créneau sans relevé (fenêtre cachée, avant l'ouverture).
pub fn slots(history: &VecDeque<Sample>, now: Instant, span: Duration, count: usize) -> Vec<Option<Sample>> {
    let mut out = vec![None; count];
    if count == 0 || span.is_zero() {
        return out;
    }
    let width = span.as_secs_f64() / count as f64;
    for sample in history {
        let age = now.saturating_duration_since(sample.at).as_secs_f64();
        if age >= span.as_secs_f64() {
            continue;
        }
        let from_end = (age / width) as usize;
        out[count - 1 - from_end.min(count - 1)] = Some(*sample);
    }
    out
}

/// Les relevés reçus : le dernier, ou pourquoi il a échoué, et les deux dernières minutes.
#[derive(Default)]
struct Readings {
    latest: Option<Usage>,
    /// Pourquoi le dernier relevé a échoué (plateforme sans relevé, liste illisible).
    error: Option<String>,
    history: VecDeque<Sample>,
}

impl Readings {
    /// Un échec efface le dernier relevé (le bouton disparaît) mais garde l'historique.
    fn record(&mut self, result: Result<Usage, String>, now: Instant) {
        match result {
            Ok(usage) => {
                self.history.push_back(Sample { at: now, cpu: usage.total.cpu, memory: usage.total.memory });
                while self.history.front().is_some_and(|s| now.saturating_duration_since(s.at) > HISTORY) {
                    self.history.pop_front();
                }
                self.latest = Some(usage);
                self.error = None;
            }
            Err(error) => {
                self.latest = None;
                self.error = Some(error);
            }
        }
    }
}

/// Le relevé de l'application, partagé par toutes les vues (global).
pub struct UsageMonitor {
    readings: Readings,
    /// Vues qui demandent le temps réel.
    live: usize,
    _poll: Task<()>,
}

struct UsageMonitorGlobal(Entity<UsageMonitor>);
impl Global for UsageMonitorGlobal {}

impl UsageMonitor {
    /// Le moniteur de l'application, créé (et lancé) au premier appel.
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(global) = cx.try_global::<UsageMonitorGlobal>() {
            return global.0.clone();
        }
        let monitor = cx.new(|cx| Self { readings: Readings::default(), live: 0, _poll: Self::spawn_poll(cx) });
        cx.set_global(UsageMonitorGlobal(monitor.clone()));
        monitor
    }

    pub fn latest(&self) -> Option<&Usage> {
        self.readings.latest.as_ref()
    }

    pub fn error(&self) -> Option<&str> {
        self.readings.error.as_deref()
    }

    pub fn history(&self) -> &VecDeque<Sample> {
        &self.readings.history
    }

    pub fn is_live(&self) -> bool {
        self.live > 0
    }

    /// Une vue demande (`true`) ou rend (`false`) le temps réel ; chaque demande se rend une fois.
    pub fn set_live(&mut self, on: bool, cx: &mut Context<Self>) {
        self.live = if on { self.live + 1 } else { self.live.saturating_sub(1) };
        cx.notify();
    }

    fn next_delay(&self) -> Duration {
        match (&self.readings.error, self.live > 0) {
            (Some(_), _) => RETRY,
            (None, true) => LIVE_PERIOD,
            (None, false) => PERIOD,
        }
    }

    /// Un relevé à la fois. Comme `AppUsage.tsx` : rien tant qu'aucune fenêtre n'est visible
    /// (cachée, réduite, sur un autre bureau), on regarde de nouveau à la période suivante.
    fn spawn_poll(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                let visible = cx.update(any_window_visible);
                let delay = if visible {
                    let fut = match this.update(cx, |_, cx| inser_ui::core::run(cx, |_| inser_core::usage::app_usage())) {
                        Ok(f) => f,
                        Err(_) => return,
                    };
                    let result = fut.await;
                    match this.update(cx, |this, cx| {
                        this.readings.record(result, Instant::now());
                        cx.notify();
                        this.next_delay()
                    }) {
                        Ok(delay) => delay,
                        Err(_) => return,
                    }
                } else {
                    PERIOD
                };
                cx.background_executor().timer(delay).await;
            }
        })
    }
}

/// Une fenêtre de l'application au moins est visible (ni cachée, ni réduite, ni masquée).
fn any_window_visible(cx: &mut App) -> bool {
    cx.windows().into_iter().any(|w| w.update(cx, |_, window, _| window.is_visible()).unwrap_or(false))
}

type OpenPage = Rc<dyn Fn(&mut Window, &mut App)>;
type IsOpen = Rc<dyn Fn(&App) -> bool>;

/// L'icône « performance » : les chiffres dans l'infobulle ; rien tant qu'aucun relevé n'a réussi
/// (plateforme sans relevé).
pub struct AppUsage {
    monitor: Entity<UsageMonitor>,
    open: Option<(OpenPage, IsOpen)>,
    _observe: Subscription,
}

impl AppUsage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let monitor = UsageMonitor::global(cx);
        let observe = cx.observe(&monitor, |_, _, cx| cx.notify());
        Self { monitor, open: None, _observe: observe }
    }

    /// Un clic ouvre la page Performance (`open`) ; `is_open` : elle est affichée (bouton enfoncé).
    pub fn opens(mut self, open: impl Fn(&mut Window, &mut App) + 'static, is_open: impl Fn(&App) -> bool + 'static) -> Self {
        self.open = Some((Rc::new(open), Rc::new(is_open)));
        self
    }
}

impl Render for AppUsage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let Some(usage) = self.monitor.read(cx).latest() else { return div().into_any_element() };
        let summary: SharedString = usage_summary(&usage.total).into();
        let mut detail = usage_detail(usage);
        let selected = self.open.as_ref().is_some_and(|(_, is_open)| is_open(cx));
        if self.open.is_some() {
            detail.push_str(tr("\n\nClick to view live performance", "\n\nClic : page Performance, en temps réel"));
        }
        let detail: SharedString = detail.into();
        div()
            .id("app-usage")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(26.0))
            .rounded(px(6.0))
            .map(|d| match &self.open {
                Some((open, _)) => {
                    let open = open.clone();
                    d.role(Role::Button)
                        .aria_label("Performance")
                        .aria_description(summary)
                        .aria_selected(selected)
                        .cursor_pointer()
                        .on_click(move |_, window, cx| open(window, cx))
                }
                None => d.role(Role::Image).aria_label(summary),
            })
            .when(selected, |d| d.bg(t.fills().selected).text_color(t.fg))
            .when(!selected, |d| d.text_color(t.fg_muted).hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)))
            .child(Icon::new(Lucide::Gauge).with_size(px(14.0)))
            .tooltip(move |window, cx| inser_ui::primitives::tooltip(detail.clone(), window, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::i18n::{Language, with_language};

    const MB: u64 = 1024 * 1024;

    fn part(cpu: Option<f64>, mo: f64, processes: usize) -> Part {
        Part { cpu, memory: (mo * MB as f64) as u64, processes }
    }

    #[test]
    fn cpu_une_decimale_sous_10() {
        with_language(Language::French, || {
            assert_eq!(cpu_value(None), "—");
            assert_eq!(cpu_value(Some(0.0)), "0,0");
            assert_eq!(cpu_value(Some(3.24)), "3,2");
            assert_eq!(cpu_value(Some(9.96)), "10");
            assert_eq!(cpu_value(Some(12.4)), "12");
            assert_eq!(cpu_value(Some(100.0)), "100");
        });
    }

    #[test]
    fn memoire_mo_puis_go() {
        with_language(Language::French, || {
            assert_eq!(memory_value(412 * MB), ("412".into(), "Mo"));
            assert_eq!(memory_value((999.4 * MB as f64) as u64), ("999".into(), "Mo"));
            assert_eq!(memory_value((999.6 * MB as f64) as u64), ("1,0".into(), "Go"));
            assert_eq!(memory_value((1.23 * 1024.0 * MB as f64) as u64), ("1,2".into(), "Go"));
            assert_eq!(memory_value((12.3 * 1024.0 * MB as f64) as u64), ("12".into(), "Go"));
        });
    }

    #[test]
    fn nom_accessible_et_infobulle() {
        with_language(Language::French, || {
            let usage = Usage {
                total: part(Some(3.2), 412.0, 9),
                app: part(Some(2.5), 380.0, 6),
                harness: part(Some(0.7), 32.0, 3),
                other: part(Some(0.0), 0.0, 0),
                by_process: Vec::new(),
            };
            assert_eq!(usage_summary(&usage.total), "Consommation d'Inser : CPU 3,2 %, RAM 412 Mo");
            assert_eq!(
                usage_detail(&usage),
                [
                    "Consommation d'Inser : CPU 3,2 %, RAM 412 Mo (9 processus)",
                    "Application (Inser) : CPU 2,5 % · RAM 380 Mo · 6 processus",
                    "Harness et agents : CPU 0,7 % · RAM 32 Mo · 3 processus",
                ]
                .join("\n")
            );
            assert_eq!(usage_summary(&part(None, 412.0, 9)), "Consommation d'Inser : CPU —, RAM 412 Mo");
        });
    }

    #[test]
    fn english_units_and_tooltip() {
        let usage = Usage {
            total: part(Some(1.0), 1536.0, 3),
            app: part(Some(1.0), 412.0, 1),
            harness: part(Some(0.0), 1124.0, 2),
            other: part(None, 0.0, 0),
            by_process: Vec::new(),
        };
        assert_eq!(cpu_label(Some(12.4)), "12%");
        assert_eq!(
            usage_detail(&usage),
            [
                "Inser usage: CPU 1.0%, RAM 1.5 GB (3 processes)",
                "Application (Inser): CPU 1.0% · RAM 412 MB · 1 process",
                "Harness and agents: CPU 0.0% · RAM 1.1 GB · 2 processes",
            ].join("\n")
        );
    }

    #[test]
    fn historique_en_creneaux() {
        let now = Instant::now();
        let at = |secs_ago: u64, cpu: f64| Sample { at: now - Duration::from_secs(secs_ago), cpu: Some(cpu), memory: 0 };
        // 4 créneaux de 30 s sur 2 min ; trop vieux (130 s) : hors du graphique.
        let history: VecDeque<Sample> = [at(130, 9.0), at(100, 1.0), at(95, 2.0), at(10, 3.0), at(0, 4.0)].into();
        let cpu: Vec<Option<f64>> = slots(&history, now, HISTORY, 4).into_iter().map(|s| s.and_then(|s| s.cpu)).collect();
        // Le dernier relevé d'un créneau l'emporte ; un créneau sans relevé reste vide.
        assert_eq!(cpu, vec![Some(2.0), None, None, Some(4.0)]);
        assert!(slots(&history, now, HISTORY, 0).is_empty());
    }

    #[test]
    fn l_historique_garde_deux_minutes_et_un_echec_efface_le_dernier_releve() {
        let usage = |mo: f64| Usage {
            total: part(Some(1.0), mo, 1),
            app: part(Some(1.0), mo, 1),
            harness: Part::default(),
            other: Part::default(),
            by_process: Vec::new(),
        };
        let t0 = Instant::now();
        let mut r = Readings::default();
        r.record(Ok(usage(100.0)), t0);
        r.record(Ok(usage(200.0)), t0 + Duration::from_secs(60));
        r.record(Ok(usage(300.0)), t0 + Duration::from_secs(121));
        assert_eq!(r.history.len(), 2, "le relevé de t0 a plus de deux minutes");
        assert_eq!(r.latest.as_ref().map(|u| u.total.memory), Some(300 * MB));
        r.record(Err("illisible".into()), t0 + Duration::from_secs(122));
        assert!(r.latest.is_none());
        assert_eq!(r.error.as_deref(), Some("illisible"));
        assert_eq!(r.history.len(), 2, "un échec n'efface pas l'historique");
    }
}
