//! Page « Performance » (groupe Application) : CPU et mémoire d'inser et de tous ses processus
//! (harness, agents, terminaux, serveurs de langage), lus dans le relevé partagé
//! ([`UsageMonitor`], celui de l'icône du pied de la barre latérale).
//!
//! En temps réel (par défaut), la page demande un relevé par seconde tant qu'elle est ouverte ;
//! « En pause » fige ce qui est affiché, le relevé reprend son pas de 2 s. Deux graphiques, un
//! par mesure (jamais deux échelles sur un axe), sur les deux dernières minutes, puis la
//! répartition par groupe et les processus les plus gourmands.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui_kit::{
    AnyElement, App, Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px, relative,
};
use inser_agents_ui::widgets::settings_ui::{group, page_head, pending, row, section};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_core::usage::Usage;
use inser_ui::TokensExt as _;
use inser_ui::typography::{self, Typography as _};
use inser_workbench::UsageMonitor;
use inser_workbench::usage::{
    HISTORY, Sample, cpu_label, cpu_value, group_label, groups, memory_label, memory_value, slots,
};

use super::usage_activity::{ChartTip, TIP_DELAY, TipRow, chart_tooltip, column_hover};
use crate::controls::segmented;
use crate::roles;

/// Barres d'un graphique : une par 2 s sur deux minutes.
const BARS: usize = 60;
/// Processus listés, les plus gourmands d'abord.
const MAX_PROCESSES: usize = 25;
const MIB: f64 = 1024.0 * 1024.0;

/// Le plus petit 1, 2, 2,5 ou 5 × 10ⁿ qui couvre `value` : le haut d'une échelle lisible.
pub fn nice_ceiling(value: f64) -> f64 {
    if !value.is_finite() || value <= 0.0 {
        return 1.0;
    }
    let base = 10f64.powf(value.log10().floor());
    [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().map(|m| m * base).find(|top| *top >= value).unwrap_or(10.0 * base)
}

/// L'âge d'un relevé : « maintenant », « il y a 12 s », « il y a 1 min 5 s », « il y a 2 min ».
pub fn ago(age: Duration) -> String {
    let secs = age.as_secs();
    match (secs / 60, secs % 60) {
        (0, 0) => tr("now", "maintenant").into(),
        (0, s) => tr_format!("{s} s ago", "il y a {s} s"),
        (m, 0) => tr_format!("{m} min ago", "il y a {m} min"),
        (m, s) => tr_format!("{m} min {s} s ago", "il y a {m} min {s} s"),
    }
}

/// Le nom accessible d'un graphique : la dernière valeur et le maximum des deux minutes.
pub fn chart_summary(title: &str, values: &[f64], format: impl Fn(f64) -> String) -> String {
    match (values.last(), values.iter().copied().reduce(f64::max)) {
        (Some(last), Some(max)) => tr_format!("{title}, last two minutes: {} now, {} peak", "{title}, deux dernières minutes : {} maintenant, {} au plus", format(*last), format(max)),
        _ => tr_format!("{title}, last two minutes: no samples yet", "{title}, deux dernières minutes : pas encore de relevé"),
    }
}

/// Ce que la page affiche en pause : le relevé et l'historique au moment de la pause.
struct Frozen {
    usage: Option<Usage>,
    history: VecDeque<Sample>,
    at: Instant,
}

/// Une mesure dessinée : son titre, sa valeur dans un relevé, son échelle et son format.
struct Measure {
    key: &'static str,
    title: &'static str,
    value: fn(&Sample) -> Option<f64>,
    /// Le haut de l'échelle d'après le maximum des valeurs montrées.
    top: fn(f64) -> f64,
    format: fn(f64) -> String,
}

const CPU: Measure = Measure {
    key: "performance-cpu",
    title: "CPU",
    value: |s| s.cpu,
    // Au moins 1 %, au plus toute la machine.
    top: |max| nice_ceiling(max.max(1.0)).min(100.0),
    format: |v| cpu_label(Some(v)),
};

fn memory_measure() -> Measure {
    Measure {
        key: "performance-memory",
        title: tr("Memory", "Mémoire"),
        value: |s| Some(s.memory as f64 / MIB),
        top: |max| nice_ceiling(max.max(1.0)),
        format: |mib| memory_label((mib * MIB) as u64),
    }
}

pub struct PerformancePage {
    monitor: Entity<UsageMonitor>,
    live: bool,
    frozen: Option<Frozen>,
    _subscriptions: Vec<Subscription>,
}

impl PerformancePage {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let monitor = UsageMonitor::global(cx);
        monitor.update(cx, |m, cx| m.set_live(true, cx));
        let subscriptions = vec![
            cx.observe(&monitor, |this, _, cx| {
                if this.live {
                    cx.notify();
                }
            }),
            // La page fermée rend le temps réel qu'elle a demandé.
            cx.on_release(|this, cx| {
                if this.live {
                    this.monitor.update(cx, |m, cx| m.set_live(false, cx));
                }
            }),
        ];
        Self { monitor, live: true, frozen: None, _subscriptions: subscriptions }
    }

    fn set_live(&mut self, live: bool, cx: &mut Context<Self>) {
        if self.live == live {
            return;
        }
        self.live = live;
        self.frozen = (!live).then(|| {
            let m = self.monitor.read(cx);
            Frozen { usage: m.latest().cloned(), history: m.history().clone(), at: Instant::now() }
        });
        self.monitor.update(cx, |m, cx| m.set_live(live, cx));
        cx.notify();
    }
}

/// Une tuile : libellé, valeur en grand et son unité.
fn tile(label: &'static str, value: String, unit: &'static str, cx: &App) -> Div {
    let t = *cx.tokens();
    div()
        .min_w(px(140.0))
        .flex_1()
        .rounded(px(12.0))
        .bg(t.group)
        .px(px(14.0))
        .py(px(12.0))
        .child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(label))
        .child(
            div()
                .mt(px(4.0))
                .flex()
                .items_baseline()
                .gap(px(4.0))
                .child(
                    div()
                        .text_role(roles::FIGURE, cx)
                        .text_color(t.fg)
                        .child(value),
                )
                .child(div().text_role(typography::LABEL, cx).text_color(t.fg_muted).child(unit)),
        )
}

/// Le graphique d'une mesure sur les deux dernières minutes : une barre par créneau, une
/// info-bulle par barre, l'échelle et les bornes du temps en légende.
fn chart(m: &Measure, slots: &[Option<Sample>], now: Instant, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let points: Vec<(Sample, f64)> = slots.iter().flatten().filter_map(|s| (m.value)(s).map(|v| (*s, v))).collect();
    let values: Vec<f64> = points.iter().map(|(_, v)| *v).collect();
    let top = (m.top)(values.iter().copied().fold(0.0, f64::max));
    let current = values.last().map_or_else(|| "—".to_string(), |v| (m.format)(*v));
    let hover = column_hover(&t);
    let faint = |s: String| div().text_role(typography::CAPTION.tabular(), cx).text_color(t.fg_faint).child(s);
    let bars = slots.iter().enumerate().map(|(i, slot)| {
        let col = div().id((m.key, i)).h_full().min_w_0().flex_1().flex().flex_col_reverse().rounded_t(px(2.0));
        match slot.and_then(|s| (m.value)(&s).map(|v| (s, v))) {
            None => col.into_any_element(),
            Some((sample, v)) => {
                let tip = ChartTip {
                    title: ago(now.saturating_duration_since(sample.at)),
                    rows: vec![TipRow { provider: None, name: m.title.into(), value: (m.format)(v) }],
                    total: None,
                    note: None,
                };
                col.hover(move |s| s.bg(hover))
                    .tooltip_show_delay(TIP_DELAY)
                    .tooltip(chart_tooltip(tip))
                    .child(div().w_full().h(relative((v / top).clamp(0.0, 1.0) as f32)).min_h(px(1.0)).bg(t.accent).rounded_t(px(2.0)))
                    .into_any_element()
            }
        }
    });
    div()
        .id(m.key)
        .min_w(px(288.0))
        .flex_1()
        .rounded(px(12.0))
        .bg(t.group)
        .px(px(14.0))
        .py(px(12.0))
        .child(
            div()
                .mb(px(12.0))
                .flex()
                .items_baseline()
                .justify_between()
                .gap(px(12.0))
                .child(div().text_role(typography::LABEL.weight(FontWeight::SEMIBOLD), cx).text_color(t.fg).child(m.title))
                .child(div().text_role(typography::LABEL.tabular(), cx).text_color(t.fg_soft).child(current)),
        )
        .child(faint(tr_format!("scale 0 – {}", "échelle 0 – {}", (m.format)(top))).mb(px(4.0)))
        .child(
            div()
                .id(SharedString::from(format!("{}-bars", m.key)))
                .role(Role::Image)
                .aria_label(chart_summary(m.title, &values, m.format))
                .flex()
                .h(px(96.0))
                .items_end()
                .gap(px(1.0))
                .border_b_1()
                .border_color(t.hairline)
                .children(bars),
        )
        .child(div().mt(px(4.0)).flex().justify_between().child(faint(tr("2 min ago", "il y a 2 min").into())).child(faint(tr("now", "maintenant").into())))
        .into_any_element()
}

/// Une valeur alignée à droite d'une ligne de tableau.
fn cell(value: String, width: f32, cx: &App) -> Div {
    let t = cx.tokens();
    div().flex_none().w(px(width)).text_right().tabular_nums().text_color(t.fg_soft).child(value)
}

fn group_rows(usage: &Usage, cx: &App) -> Vec<AnyElement> {
    let t = *cx.tokens();
    groups(usage)
        .into_iter()
        .map(|(g, part)| {
            let count = if part.processes == 1 {
                tr("1 process", "1 processus").to_string()
            } else {
                tr_format!("{} processes", "{} processus", part.processes)
            };
            row()
                .text_role(typography::ROW_TITLE, cx)
                .child(div().min_w_0().flex_1().truncate().text_color(t.fg).child(group_label(g)))
                .child(cell(cpu_label(part.cpu), 64.0, cx))
                .child(cell(memory_label(part.memory), 72.0, cx))
                .child(cell(count, 96.0, cx).text_color(t.fg_muted))
                .into_any_element()
        })
        .collect()
}

fn process_rows(usage: &Usage, cx: &App) -> Vec<AnyElement> {
    let t = *cx.tokens();
    usage
        .by_process
        .iter()
        .take(MAX_PROCESSES)
        .map(|p| {
            let name = if p.name.is_empty() { format!("PID {}", p.pid) } else { p.name.clone() };
            row()
                .text_role(typography::ROW_TITLE, cx)
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(div().truncate().text_color(t.fg).child(name))
                        .child(
                            div()
                                .truncate()
                                .text_role(typography::DESCRIPTION, cx)
                                .text_color(t.fg_muted)
                                .child(format!("PID {} · {}", p.pid, group_label(p.group))),
                        ),
                )
                .child(cell(cpu_label(p.cpu), 64.0, cx))
                .child(cell(memory_label(p.memory), 72.0, cx))
                .into_any_element()
        })
        .collect()
}

impl Render for PerformancePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (usage, history, now) = match &self.frozen {
            Some(f) => (f.usage.clone(), f.history.clone(), f.at),
            None => {
                let m = self.monitor.read(cx);
                (m.latest().cloned(), m.history().clone(), Instant::now())
            }
        };
        let error = self.monitor.read(cx).error().map(str::to_owned);
        let this = cx.entity().downgrade();
        let mode = segmented(
            "performance-live",
            &self.live,
            vec![(true, tr("Live", "Temps réel").into()), (false, tr("Paused", "En pause").into())],
            move |live, _, cx| {
                this.update(cx, |page, cx| page.set_live(live, cx)).ok();
            },
            cx,
        );
        let help = tr(
            "CPU and memory use for Inser and its processes, including the harness, agents, terminals and language servers. Sampled every second.",
            "CPU et mémoire d'Inser et de tous ses processus (harness, agents, terminaux, serveurs de langage), relevés chaque seconde.",
        );
        let head = page_head("Performance", help, Some(mode), cx);
        let Some(usage) = usage else {
            let message = match error {
                Some(e) => tr_format!("Sample unavailable: {e}", "Relevé indisponible : {e}"),
                None => tr("Waiting for the first sample…", "Premier relevé…").into(),
            };
            return div().child(head).child(group([pending(message, cx)], cx)).into_any_element();
        };
        let slots = slots(&history, now, HISTORY, BARS);
        let (memory, unit) = memory_value(usage.total.memory);
        let listed = usage.by_process.len();
        let processes_note = if listed > MAX_PROCESSES {
            tr_format!("{listed} total · top {MAX_PROCESSES} by resource use", "{listed} au total · les {MAX_PROCESSES} plus gourmands")
        } else {
            tr_format!("{listed} total", "{listed} au total")
        };
        div()
            .child(head)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(12.0))
                    .child(tile("CPU", cpu_value(usage.total.cpu), "%", cx))
                    .child(tile(tr("Memory", "Mémoire"), memory, unit, cx))
                    .child(tile(tr("Processes", "Processus"), usage.total.processes.to_string(), "", cx)),
            )
            .child(section(
                "performance-history",
                tr("Last two minutes", "Les deux dernières minutes"),
                None,
                false,
                div().flex().flex_wrap().gap(px(12.0)).child(chart(&CPU, &slots, now, cx)).child(chart(&memory_measure(), &slots, now, cx)),
                cx,
            ))
            .child(section("performance-groups", tr("By group", "Par groupe"), None, false, group(group_rows(&usage, cx), cx), cx))
            .child(section(
                "performance-processes",
                tr("Processes", "Processus"),
                Some(processes_note.into_any_element()),
                false,
                group(process_rows(&usage, cx), cx),
                cx,
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn haut_d_echelle_lisible() {
        assert_eq!(nice_ceiling(0.0), 1.0);
        assert_eq!(nice_ceiling(f64::NAN), 1.0);
        assert_eq!(nice_ceiling(0.7), 1.0);
        assert_eq!(nice_ceiling(1.0), 1.0);
        assert_eq!(nice_ceiling(1.3), 2.0);
        assert_eq!(nice_ceiling(2.2), 2.5);
        assert_eq!(nice_ceiling(3.0), 5.0);
        assert_eq!(nice_ceiling(7.0), 10.0);
        assert_eq!(nice_ceiling(161.0), 200.0);
        assert_eq!(nice_ceiling(1200.0), 2000.0);
        // Le CPU ne dépasse jamais toute la machine.
        assert_eq!((CPU.top)(73.0), 100.0);
        assert_eq!((CPU.top)(0.1), 1.0);
    }

    #[test]
    fn age_d_un_releve() {
        assert_eq!(ago(Duration::from_millis(400)), "now");
        assert_eq!(ago(Duration::from_secs(12)), "12 s ago");
        assert_eq!(ago(Duration::from_secs(65)), "1 min 5 s ago");
        assert_eq!(ago(Duration::from_secs(120)), "2 min ago");
    }

    #[test]
    fn nom_accessible_d_un_graphique() {
        use inser_core::i18n::{Language, with_language};
        assert_eq!(chart_summary("CPU", &[], CPU.format), "CPU, last two minutes: no samples yet");
        assert_eq!(
            chart_summary("CPU", &[3.24, 12.4, 1.0], CPU.format),
            "CPU, last two minutes: 1.0% now, 12% peak"
        );
        let memory = memory_measure();
        assert_eq!(chart_summary(memory.title, &[412.0], memory.format), "Memory, last two minutes: 412 MB now, 412 MB peak");
        with_language(Language::French, || {
            assert_eq!(
                chart_summary(CPU.title, &[3.24, 12.4, 1.0], CPU.format),
                "CPU, deux dernières minutes : 1,0 % maintenant, 12 % au plus"
            );
            let memory = memory_measure();
            assert_eq!(
                chart_summary(memory.title, &[412.0], memory.format),
                "Mémoire, deux dernières minutes : 412 Mo maintenant, 412 Mo au plus"
            );
        });
    }
}
