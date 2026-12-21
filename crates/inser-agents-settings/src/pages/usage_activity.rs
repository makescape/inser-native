//! Activité de la page « Forfait et usage » (`settings/UsageActivityPanel.tsx`, AC-5.1) : chiffres,
//! calendrier de 53 semaines (lundi en haut, Tours / Tokens), tokens sur 30 jours et tours par
//! heure, par fournisseur. Couleurs tirées du thème (`provider_tone`, accent), chaque graphique a
//! son résumé et ses chiffres en texte (repliés). Les historiques locaux ne sont lus que si
//! l'utilisateur l'a demandé (`usage_prefs.local`, choix retenu).

use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyView, App, Context, Div, ElementId, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Rgba, Role, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
    relative,
};
use inser_agents::harness::{EngineDescriptor, ProviderActivity};
use inser_agents::settings::usage_activity_store::{JournalActivity, LocalActivityRead, UsageActivityStore};
use inser_agents::store::AgentsStore;
use inser_agents::usage_activity::{
    Column, Day, HeatMetric, activity_cost, compact, count, day_label, day_short, heatmap, local_day, merge_days, merge_providers,
    SourceUsage, journal_empty_hint, metric_text, plural, provider_tone, select_providers, share, sources, streaks, tokens_by_day, turns_by_hour,
};
use inser_agents::usage_summary::{HeatPref, estimated_usd, format_usd, provider_label};
use inser_agents::zone::LocalZone;
use inser_agents_ui::theme::alpha;
use inser_agents_ui::widgets::settings_ui::{WithFocus, failed, focusable, group, row, toggle_named};
use inser_agents_ui::widgets::status::{NOW_EVERY, tick_every};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::appearance::FONT_SANS;
use inser_ui::primitives::{Lucide, pulse, skeleton, tooltip};
use inser_ui::typography::{self, Leading, Typography as _, leading, size};
use inser_ui::{Tokens, TokensExt as _};

use crate::controls::segmented;
use crate::roles;

/// Lignes du calendrier : un jour sur deux nommé, comme Codescape.
fn weekday_rows() -> [&'static str; 7] {
    [tr("Mon", "Lun"), "", tr("Wed", "Mer"), "", tr("Fri", "Ven"), "", ""]
}

/// Fond d'un jour du calendrier selon son cran (0 : aucun travail).
pub fn heat_color(level: u8, t: &Tokens) -> Rgba {
    match level {
        0 => t.hairline,
        1 => alpha(t.accent, 0.35),
        2 => alpha(t.accent, 0.55),
        3 => alpha(t.accent, 0.8),
        _ => t.accent,
    }
}

/// La couleur d'un fournisseur dans les graphiques (token du thème nommé par `provider_tone`).
pub fn tone_color(provider: &str, t: &Tokens) -> Rgba {
    match provider_tone(provider) {
        "agent_claude" => t.agent_claude,
        "agent_codex" => t.agent_codex,
        "agent_opencode" => t.agent_opencode,
        _ => t.fg_muted,
    }
}

// ---------- logique de la vue (pure) ----------

/// Les chiffres de la carte du haut.
#[derive(Debug, Clone, PartialEq)]
pub struct Figures {
    pub turns: u64,
    pub tasks: u64,
    pub tokens: u64,
    pub cost: Option<f64>,
    pub partial: bool,
    pub estimated: bool,
    pub current: u32,
    pub longest: u32,
}

pub fn figures(data: &[ProviderActivity], only: Option<&str>, days: &BTreeMap<i64, Day>, today: i64) -> Figures {
    let (cost, complete) = activity_cost(data, only);
    let active = days.iter().filter(|(_, d)| d.turns > 0).map(|(day, _)| *day);
    let (current, longest) = streaks(active, today);
    let tasks = select_providers(data, only).iter().map(|p| p.tasks).sum();
    Figures {
        turns: days.values().map(|d| d.turns).sum(),
        tasks,
        tokens: days.values().map(|d| d.tokens).fold(0_u64, u64::saturating_add),
        cost,
        partial: cost.is_some() && !complete,
        estimated: select_providers(data, only).iter().any(|p| p.cost_estimated && p.cost_usd.is_some()),
        current,
        longest,
    }
}

fn amount(usd: Option<f64>, estimated: bool) -> String {
    match usd {
        Some(usd) if estimated => estimated_usd(usd),
        Some(usd) => format_usd(usd),
        None => tr("Unpriced", "Sans prix").into(),
    }
}

/// La couverture exacte manque sur certaines versions du Kernel. Ne pas la déduire du prix.
fn source_text(row: &SourceUsage) -> String {
    let coverage = match row.priced {
        None => tr("partial, coverage unknown", "partiel, couverture inconnue").to_owned(),
        Some(n) if n < row.tokens => tr_format!(
            "{} unpriced token{s}", "{} token{s} sans prix", count(row.tokens - n), s = if row.tokens - n == 1 { "" } else { "s" }
        ),
        _ => tr("all tokens priced", "tous les tokens tarifés").into(),
    };
    format!("{} · {} · {} · {}", row.name, plural(row.tokens, "token"), amount(row.cost, row.estimated), coverage)
}

fn cost_note(f: &Figures, sources: &[SourceUsage]) -> String {
    let mut s = String::from(tr(
        "53 weeks at API rates, excluding your subscription.",
        "53 semaines au tarif API, hors abonnement.",
    ));
    if f.tokens == 0 && f.cost.is_none() {
        s.push_str(tr(" No token usage recorded.", " Aucun token mesuré."));
    } else if f.cost.is_none() {
        s.push_str(tr(" No price available for these tokens.", " Aucun tarif disponible pour ces tokens."));
    } else if f.partial {
        s.push_str(tr(" Partial total.", " Total partiel."));
    }
    if f.estimated {
        s.push_str(tr(" ≈ marks an estimate.", " ≈ indique une estimation."));
    }
    if sources.iter().any(|r| r.reference || (r.name != "Kernel" && r.estimated))
        && let Some(date) = inser_core::local_activity::prices_as_of()
    {
        s.push_str(&tr_format!(" Codex reference rates as of {date}.", " Tarifs de référence Codex du {date}."));
    }
    if sources.iter().any(|r| r.reference) {
        s.push_str(tr(
            " A missing service tier uses the Standard reference rate. Unsupported tiers stay unpriced.",
            " Si le niveau de service est absent, l’estimation utilise le tarif Standard. Un niveau non pris en charge reste sans prix.",
        ));
    }
    s
}

/// Résumé d'un graphique empilé (`role=img`).
pub fn stacked_summary(caption: &str, columns: &[Column], format: &dyn Fn(u64) -> String) -> String {
    let totals: Vec<u64> = columns.iter().map(|c| c.values.iter().sum()).collect();
    let max = totals.iter().copied().max().unwrap_or(0);
    let sum: u64 = totals.iter().sum();
    match totals.iter().position(|v| *v == max).filter(|_| max > 0).and_then(|i| columns.get(i)) {
        Some(peak) => tr_format!("{caption}: {} total, peak {} ({})", "{caption} : {} en tout, au plus {} ({})", format(sum), format(max), peak.label),
        None => tr_format!("{caption}: no data", "{caption} : aucune valeur"),
    }
}

/// Info-bulle d'une colonne : sa valeur, celle de chaque fournisseur s'il y en a plusieurs, sa part.
pub fn stacked_tip(c: &Column, total: u64, sum: u64, names: &[String], of: &str, format: &dyn Fn(u64) -> String) -> String {
    let mut lines = vec![tr_format!("{}: {}", "{} : {}", c.label, format(total))];
    if names.len() > 1 {
        lines.extend(c.values.iter().zip(names).filter(|(v, _)| **v > 0).map(|(v, n)| tr_format!("{n}: {}", "{n} : {}", format(*v))));
    }
    lines.extend(share(total, sum, of));
    lines.join("\n")
}

/// Une ligne de l'info-bulle d'un graphique : la pastille du fournisseur (`None` : inconnu), son
/// nom et sa valeur.
#[derive(Debug, Clone, PartialEq)]
pub struct TipRow {
    pub provider: Option<String>,
    pub name: String,
    pub value: String,
}

/// L'info-bulle d'un graphique, à la manière du chart tooltip de shadcn : le point survolé (jour,
/// heure), une ligne par fournisseur, le total s'il y en a plusieurs, puis une note (part, vide).
/// Son texte ([`stacked_tip`], résumés) reste celui des lecteurs d'écran.
#[derive(Debug, Clone, PartialEq)]
pub struct ChartTip {
    pub title: String,
    pub rows: Vec<TipRow>,
    pub total: Option<String>,
    pub note: Option<String>,
}

/// L'info-bulle d'une colonne empilée : ses fournisseurs non nuls, le total s'ils sont plusieurs, sa part.
pub fn stacked_card(c: &Column, total: u64, sum: u64, names: &[String], providers: &[String], of: &str, format: &dyn Fn(u64) -> String) -> ChartTip {
    let rows: Vec<TipRow> = c
        .values
        .iter()
        .zip(names.iter().zip(providers))
        .filter(|(v, _)| **v > 0)
        .map(|(v, (name, provider))| TipRow { provider: Some(provider.clone()), name: name.clone(), value: format(*v) })
        .collect();
    let total_line = (rows.len() != 1).then(|| format(total));
    ChartTip { title: c.label.clone(), rows, total: total_line, note: share(total, sum, of) }
}

/// L'info-bulle d'un jour du calendrier : la valeur de chaque fournisseur ce jour-là, ou « Aucune activité ».
pub fn calendar_card(day: i64, metric: HeatMetric, charted: &[&ProviderActivity], names: &[String]) -> ChartTip {
    let values: Vec<u64> = charted
        .iter()
        .map(|p| p.days.iter().find(|d| d.day == day).map_or(0, |d| if metric == HeatMetric::Turns { d.turns } else { d.tokens }))
        .collect();
    let rows: Vec<TipRow> = values
        .iter()
        .zip(charted.iter().zip(names))
        .filter(|(v, _)| **v > 0)
        .map(|(v, (p, name))| TipRow { provider: Some(p.provider.clone()), name: name.clone(), value: metric_text(metric, *v) })
        .collect();
    ChartTip {
        title: day_label(day, true),
        total: (rows.len() > 1).then(|| metric_text(metric, values.iter().sum())),
        note: rows.is_empty().then(|| tr("No activity", "Aucune activité").to_string()),
        rows,
    }
}

/// Ce que le panneau lit encore avant de pouvoir montrer des chiffres justes (squelette à la
/// place des valeurs, jamais des zéros) ; `None` : ils s'affichent, ou la lecture a échoué et le
/// refus le dit. Les historiques locaux demandés comptent dès l'interrupteur, avant même que leur
/// lecture parte.
pub fn reading_label(journal: &JournalActivity, local_on: bool, local: &LocalActivityRead) -> Option<&'static str> {
    if journal.unsupported {
        return None;
    }
    if journal.read.data.is_none() {
        return journal.read.error.is_none().then_some(tr("Loading activity…", "Lecture de l'activité…"));
    }
    (local_on && local.read.data.is_none() && local.read.error.is_none()).then_some(tr("Loading local history…", "Lecture des historiques locaux…"))
}

fn heat_metric(pref: HeatPref) -> HeatMetric {
    match pref {
        HeatPref::Turns => HeatMetric::Turns,
        HeatPref::Tokens => HeatMetric::Tokens,
    }
}

// ---------- vue ----------

/// Le panneau « Activité » (vue) ; `set_only` restreint à un fournisseur (onglet d'un compte).
pub struct UsageActivityPanel {
    store: Entity<AgentsStore>,
    activity: Entity<UsageActivityStore>,
    only: Option<String>,
    /// Détails en texte dépliés (« Voir les chiffres »).
    open: HashSet<&'static str>,
    _tick: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl UsageActivityPanel {
    pub fn new(only: Option<String>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let activity = UsageActivityStore::global(cx);
        let subscriptions = vec![cx.observe(&store, |_, _, cx| cx.notify()), cx.observe(&activity, |_, _, cx| cx.notify())];
        Self { store, activity, only, open: HashSet::new(), _tick: tick_every(NOW_EVERY, cx), _subscriptions: subscriptions }
    }

    pub fn set_only(&mut self, only: Option<String>, cx: &mut Context<Self>) {
        if self.only != only {
            self.only = only;
            cx.notify();
        }
    }

    fn set_local(&mut self, on: bool, cx: &mut App) {
        self.store.update(cx, |s, cx| s.set_usage_prefs(|p| p.local = on, cx));
        if on {
            self.activity.update(cx, |a, cx| a.load_local(false, cx)).detach();
        } else {
            self.activity.update(cx, |a, cx| a.drop_local(cx));
        }
    }

    /// Le détail en texte d'un graphique, replié.
    fn text_equivalent(&self, key: &'static str, summary: String, body: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let open = self.open.contains(key);
        div()
            .mt(px(8.0))
            .text_role(typography::DESCRIPTION, cx)
            .text_color(t.fg_muted)
            .child({
                // `<summary>` : arrêt de Tab, Entrée / Espace ouvrent.
                let on_toggle = cx.listener(move |this, _, _, cx| {
                    if !this.open.remove(key) {
                        this.open.insert(key);
                    }
                    cx.notify();
                });
                let sid = ElementId::Name(format!("usage-details-{key}").into());
                WithFocus::new(sid.clone(), move |focus, _, cx| {
                focusable(div().id(sid), &focus, true, cx)
                    .role(gpui_kit::Role::Button)
                    .aria_label(summary.clone())
                    .aria_expanded(open)
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .w_auto()
                    .rounded(px(4.0))
                    .px(px(2.0))
                    // Texte nu : 2 px de marge pour que l'anneau intérieur ne touche pas le libellé, rendus
                    // par une marge négative (la rangée ne change pas de hauteur).
                    .py(px(2.0))
                    .my(px(-2.0))
                    .cursor_pointer()
                    .hover(move |s| s.text_color(t.fg))
                    .on_click(on_toggle)
                    .child(Icon::new(if open { Lucide::ChevronDown } else { Lucide::ChevronRight }).with_size(px(12.0)))
                    .child(summary)
                    .into_any_element()
                })
            })
            .when(open, |d| d.child(div().id(ElementId::Name(format!("usage-details-body-{key}").into())).mt(px(6.0)).max_h(px(256.0)).overflow_y_scroll().child(body)))
            .into_any_element()
    }
}

/// Table en texte : en-têtes, puis lignes (première colonne à gauche, les autres à droite).
fn text_table(head: Vec<String>, rows: Vec<Vec<(String, Option<String>)>>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let cell = |i: usize| {
        let d = div().py(px(2.0));
        if i == 0 { d.flex_1().min_w_0().text_color(t.fg_soft) } else { d.w(px(96.0)).flex_none().text_right().text_color(t.fg) }
    };
    div()
        .text_role(typography::LABEL.tabular(), cx)
        .child(
            div().flex().text_role(typography::SECTION_HEADER, cx).text_color(t.fg_muted).children(
                head.into_iter().enumerate().map(|(i, h)| {
                    let d = div().py(px(4.0));
                    if i == 0 { d.flex_1() } else { d.w(px(96.0)).flex_none().text_right() }.child(h)
                }),
            ),
        )
        .children(rows.into_iter().enumerate().map(|(r, cells)| {
            div().flex().children(cells.into_iter().enumerate().map(move |(i, (value, title))| {
                cell(i)
                    .id(ElementId::Name(format!("cell-{r}-{i}").into()))
                    .when_some(title, |d, title| d.tooltip(move |w, cx| tooltip(title.clone(), w, cx)))
                    .child(value)
            }))
        }))
        .into_any_element()
}

/// Un chiffre de la carte du haut ; `None` : en lecture, un squelette de la hauteur de la valeur.
fn figure(id: &'static str, label: &'static str, value: Option<String>, title: Option<String>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let id = ElementId::Name(id.into());
    let value: AnyElement = match value {
        Some(value) => div()
            .id(id)
            .truncate()
            .tabular_nums()
            .when_some(title, |d, title| d.tooltip(move |w, cx| tooltip(title.clone(), w, cx)))
            .child(value)
            .into_any_element(),
        None => div().h_full().flex().items_center().child(skeleton(id, div().h(px(16.0)).w(px(64.0)), cx)).into_any_element(),
    };
    div()
        .min_w(px(104.0))
        .flex_1()
        .child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(label))
        .child(
            div()
                .mt(px(2.0))
                .h(px(24.0))
                .text_role(roles::FIGURE.size(size::HEADING_SM).leading(Leading::Px(leading::ROW_PX)), cx)
                .text_color(t.fg)
                .child(value),
        )
        .into_any_element()
}

/// Une ligne de texte en lecture : un squelette de `width` à la hauteur de la ligne (`line` px à
/// l'échelle 1, mis à l'échelle comme le texte qu'il remplace).
fn text_skeleton(id: impl Into<ElementId>, width: gpui_kit::DefiniteLength, line: f32, cx: &App) -> Div {
    let line = f32::from(typography::scaled(line, cx));
    div().h(px(line)).flex().items_center().child(skeleton(id, div().h(px((line - 8.0).max(8.0))).w(width), cx))
}

/// Un paragraphe où des mots en mono (`code`) coulent avec le texte : chaque mot est un élément
/// d'une ligne qui passe à la ligne ; une ponctuation collée au code lui reste attachée.
pub(crate) fn prose(parts: &[(&str, bool)], cx: &App) -> AnyElement {
    // Mots : (texte, mono, collé au précédent).
    let mut words: Vec<(String, bool, bool)> = Vec::new();
    for (part, mono) in parts {
        if *mono {
            words.push((part.to_string(), true, false));
            continue;
        }
        let glued = !part.starts_with(char::is_whitespace);
        for (i, w) in part.split_whitespace().enumerate() {
            words.push((w.to_string(), false, i == 0 && glued));
        }
    }
    // Groupes insécables : un mot et ceux qui lui sont collés.
    let mut groups: Vec<Vec<(String, bool)>> = Vec::new();
    for (w, mono, glued) in words {
        match groups.last_mut() {
            Some(g) if glued => g.push((w, mono)),
            _ => groups.push(vec![(w, mono)]),
        }
    }
    div()
        .flex()
        .flex_wrap()
        .items_baseline()
        .gap_x(typography::scaled(3.5, cx))
        .children(groups.into_iter().map(|g| {
            div().flex().items_baseline().children(g.into_iter().map(|(w, mono)| {
                let d = div().whitespace_nowrap();
                if mono { d.text_role(roles::MONO, cx) } else { d }.child(w)
            }))
        }))
        .into_any_element()
}

/// Encadré d'information (`group`, Info `fg-muted`).
pub(crate) fn info_box(body: impl IntoElement, aside: Option<AnyElement>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    div()
        .flex()
        .items_start()
        .gap(px(10.0))
        .rounded(px(12.0))
        .bg(t.group)
        .px(px(14.0))
        .py(px(10.0))
        .child(div().mt(px(2.0)).flex_none().text_color(t.fg_muted).child(Icon::new(Lucide::Info).with_size(px(15.0))))
        .child(div().min_w_0().flex_1().text_role(typography::LABEL, cx).text_color(t.fg_soft).child(body))
        .children(aside)
        .into_any_element()
}

/// Survol d'un graphique : l'info-bulle vient presque aussitôt (500 ms par défaut dans GPUI).
pub(crate) const TIP_DELAY: Duration = Duration::from_millis(60);

/// Le constructeur de l'info-bulle d'un graphique ([`ChartTip`]) : carte `raised`, filet
/// `hairline`, rayon 8 px, ombre de gpui-kit.
pub(crate) fn chart_tooltip(tip: ChartTip) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let tip = Rc::new(tip);
    move |window, cx| {
        let t = *cx.tokens();
        let tip = tip.clone();
        Tooltip::element(move |_, cx| tip_card(&tip, cx))
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(8.0))
            .bg(t.raised)
            .border_color(t.hairline)
            .build(window, cx)
    }
}

fn tip_card(tip: &ChartTip, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let value = |v: String| div().flex_none().text_right().tabular_nums().text_color(t.fg).child(v);
    div()
        .min_w(px(160.0))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .text_role(typography::TOOLTIP, cx)
        .child(div().mb(px(2.0)).font_weight(typography::rendered_weight(FONT_SANS, FontWeight::MEDIUM)).text_color(t.fg).child(tip.title.clone()))
        .children(tip.rows.iter().map(|r| {
            let swatch = r.provider.as_deref().map_or(t.fg_muted, |p| tone_color(p, &t));
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().flex_none().size(px(8.0)).rounded(px(2.0)).bg(swatch))
                .child(div().min_w_0().flex_1().pr(px(12.0)).truncate().text_color(t.fg_muted).child(r.name.clone()))
                .child(value(r.value.clone()))
        }))
        .when_some(tip.total.clone(), |d, total| {
            d.child(
                div()
                    .mt(px(2.0))
                    .pt(px(4.0))
                    .border_t_1()
                    .border_color(t.hairline)
                    .flex()
                    .items_center()
                    .child(div().flex_1().pr(px(12.0)).text_color(t.fg_muted).child("Total"))
                    .child(value(total)),
            )
        })
        .when_some(tip.note.clone(), |d, note| d.child(div().text_color(t.fg_faint).child(note)))
        .into_any_element()
}

/// Le fond d'une colonne survolée (le curseur des graphiques de shadcn), tiré de `fg`.
pub(crate) fn column_hover(t: &Tokens) -> Rgba {
    alpha(t.fg, 0.07)
}

struct Stacked {
    key: &'static str,
    title: &'static str,
    columns: Vec<Column>,
    of: &'static str,
    ticks: Vec<String>,
    head: &'static str,
    tokens: bool,
}

impl UsageActivityPanel {
    /// Le calendrier ; en lecture (`reading`), la même grille, vide et pulsante, sans info-bulle ni résumé.
    #[allow(clippy::too_many_arguments)]
    fn calendar(
        &self,
        days: &BTreeMap<i64, Day>,
        today: i64,
        metric: HeatMetric,
        charted: &[&ProviderActivity],
        names: &[String],
        reading: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.tokens();
        let map = heatmap(days, today, metric);
        let store = self.store.clone();
        let choice = segmented(
            "usage-heat",
            &metric,
            vec![(HeatMetric::Turns, tr("Turns", "Tours").into()), (HeatMetric::Tokens, "Tokens".into())],
            move |m, _, cx| {
                store.update(cx, |s, cx| {
                    s.set_usage_prefs(|p| p.heat = if m == HeatMetric::Turns { HeatPref::Turns } else { HeatPref::Tokens }, cx)
                })
            },
            cx,
        );
        let active: Vec<i64> = map.weeks.iter().flat_map(|w| w.cells.iter()).filter(|c| c.value > 0 && !c.future).map(|c| c.day).collect();
        // La rangée des mois suit l'interligne de son texte, à l'échelle comme lui.
        let month_row = typography::scaled(leading::COMPACT_PX, cx);
        let label_col = div()
            .w(px(28.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(div().h(month_row))
            .children(weekday_rows().iter().map(|r| {
                div().flex_1().flex().items_center().text_role(typography::MICRO, cx).text_color(t.fg_muted).child(*r)
            }));
        let weeks = map.weeks.iter().map(|w| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .h(month_row)
                        .text_role(typography::MICRO.leading(Leading::Px(leading::COMPACT_PX)), cx)
                        .whitespace_nowrap()
                        .text_color(t.fg_muted)
                        .child(w.month.unwrap_or("")),
                )
                .children(w.cells.iter().map(|c| {
                    let cell = div().id(ElementId::Name(format!("heat-{}", c.day).into())).w_full().aspect_ratio(1.0).rounded(px(2.0));
                    if c.future {
                        cell
                    } else if reading {
                        cell.bg(t.hairline)
                    } else {
                        let ring = column_hover(&t);
                        cell.bg(heat_color(c.level, &t))
                            .hover(move |s| s.shadow(vec![gpui_kit::BoxShadow { color: ring.into(), offset: gpui_kit::point(px(0.0), px(0.0)), blur_radius: px(0.0), spread_radius: px(1.5), inset: false }]))
                            .tooltip_show_delay(TIP_DELAY)
                            .tooltip(chart_tooltip(calendar_card(c.day, metric, charted, names)))
                    }
                }))
        });
        let grid = div().flex_1().min_w_0().flex().gap(px(2.0)).children(weeks);
        let grid: AnyElement = if reading {
            pulse("usage-calendar-pulse", grid)
        } else {
            grid.into_any_element()
        };
        let rows: Vec<Vec<(String, Option<String>)>> = active
            .iter()
            .rev()
            .map(|day| {
                let d = days.get(day).copied().unwrap_or_default();
                vec![
                    (day_label(*day, true), None),
                    (count(d.turns), None),
                    (compact(d.tokens as f64), Some(plural(d.tokens, "token"))),
                ]
            })
            .collect();
        let details: Option<AnyElement> = if reading {
            Some(div().mt(px(8.0)).child(text_skeleton("usage-calendar-details-skeleton", px(200.0).into(), leading::ROW_PX, cx)).into_any_element())
        } else {
            (!active.is_empty()).then(|| {
                let table = text_table(vec![tr("Day", "Jour").into(), tr("Turns", "Tours").into(), "Tokens".into()], rows, cx);
                self.text_equivalent("calendar", tr_format!("Show {} with activity as text", "Voir les {} actifs en texte", plural(active.len() as u64, tr("day", "jour"))), table, cx)
            })
        };
        div()
            .rounded(px(12.0))
            .bg(t.group)
            .px(px(14.0))
            .py(px(12.0))
            .child(
                div()
                    .mb(px(12.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("usage-calendar-title")
                            .role(gpui_kit::Role::Heading)
                            .aria_label(tr("Activity over the last 12 months", "Activité des 12 derniers mois"))
                            .min_w_0()
                            .flex_1()
                            .text_role(typography::SECTION_HEADER, cx)
                            .text_color(t.fg)
                            .child(tr("Activity over the last 12 months", "Activité des 12 derniers mois")),
                    )
                    .child(choice),
            )
            .child(div().flex().gap(px(2.0)).child(label_col).child(grid))
            .child(
                div()
                    .mt(px(10.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .text_role(typography::DESCRIPTION, cx)
                    .text_color(t.fg_muted)
                    .child(if reading {
                        text_skeleton("usage-calendar-summary", px(160.0).into(), leading::ROW_PX, cx).into_any_element()
                    } else {
                        div().child(map.summary.clone()).into_any_element()
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .child(div().pr(px(3.0)).child(tr("Less", "Moins")))
                            .children((0..5u8).map(|l| div().size(px(11.0)).rounded(px(2.0)).bg(heat_color(l, &t))))
                            .child(div().pl(px(3.0)).child(tr("More", "Plus"))),
                    ),
            )
            .children(details)
            .into_any_element()
    }

    /// Un graphique empilé ; en lecture (`reading`), un squelette à la place des barres et du détail.
    fn stacked(&self, s: Stacked, names: &[String], providers: &[String], reading: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let metric = if s.tokens { HeatMetric::Tokens } else { HeatMetric::Turns };
        let format: Box<dyn Fn(u64) -> String> = Box::new(move |n| metric_text(metric, n));
        let totals: Vec<u64> = s.columns.iter().map(|c| c.values.iter().sum()).collect();
        let max = totals.iter().copied().max().unwrap_or(0);
        let sum: u64 = totals.iter().sum();
        let legend = (!names.is_empty()).then(|| {
            div().flex().flex_wrap().gap_x(px(12.0)).gap_y(px(4.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).children(
                names.iter().zip(providers).map(|(n, p)| {
                    div().flex().items_center().gap(px(6.0)).child(div().size(px(8.0)).rounded(px(2.0)).bg(tone_color(p, &t))).child(n.clone())
                }),
            )
        });
        let hover = column_hover(&t);
        let bars = s.columns.iter().zip(&totals).map(|(c, total)| {
            let card = stacked_card(c, *total, sum, names, providers, s.of, &*format);
            let col = div()
                .id(ElementId::Name(format!("{}-{}", s.key, c.key).into()))
                .role(Role::Image)
                .aria_label(stacked_tip(c, *total, sum, names, s.of, &*format))
                .h_full()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col_reverse()
                .rounded_t(px(2.0))
                .hover(move |st| st.bg(hover))
                .tooltip_show_delay(TIP_DELAY)
                .tooltip(chart_tooltip(card));
            if *total == 0 {
                col.child(div().h(px(1.0)).w_full().bg(t.hairline))
            } else {
                let last = c.values.iter().rposition(|v| *v > 0);
                col.children(c.values.iter().zip(providers).enumerate().filter(|(_, (v, _))| **v > 0).map(|(i, (v, p))| {
                    let h = (*v as f32 / max as f32).max(0.02);
                    div().w_full().h(relative(h)).bg(tone_color(p, &t)).when(Some(i) == last, |d| d.rounded_t(px(2.0)))
                }))
            }
        });
        let multi = names.len() > 1;
        let mut head = vec![s.head.to_string()];
        if multi {
            head.extend(names.iter().cloned());
        }
        head.push("Total".into());
        let rows: Vec<Vec<(String, Option<String>)>> = s
            .columns
            .iter()
            .zip(&totals)
            .filter(|(_, total)| **total > 0)
            .map(|(c, total)| {
                let mut r = vec![(c.label.clone(), None)];
                if multi {
                    r.extend(c.values.iter().map(|v| (format(*v), None)));
                }
                r.push((format(*total), None));
                r
            })
            .collect();
        let details: Option<AnyElement> = if reading {
            Some(div().mt(px(8.0)).child(text_skeleton(ElementId::Name(format!("{}-details-skeleton", s.key).into()), px(112.0).into(), leading::ROW_PX, cx)).into_any_element())
        } else {
            (sum > 0).then(|| {
                let table = text_table(head, rows, cx);
                self.text_equivalent(s.key, tr("Show figures", "Voir les chiffres").into(), table, cx)
            })
        };
        let chart: AnyElement = if reading {
            skeleton(ElementId::Name(format!("{}-skeleton", s.key).into()), div().h(px(96.0)).w_full(), cx)
        } else {
            div()
                .id(ElementId::Name(format!("{}-bars", s.key).into()))
                .role(Role::Image)
                .aria_label(stacked_summary(s.title, &s.columns, &*format))
                .flex()
                .h(px(96.0))
                .items_end()
                .gap(px(1.0))
                .children(bars)
                .into_any_element()
        };
        div()
            .id(s.key)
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
                    .flex_wrap()
                    .items_baseline()
                    .gap_x(px(12.0))
                    .gap_y(px(4.0))
                    .child(
                        // Id local : unique sous celui du graphique (`s.key`).
                        div()
                            .id("title")
                            .role(gpui_kit::Role::Heading)
                            .aria_label(s.title)
                            // Base automatique : la légende passe sous le titre quand la place manque,
                            // plutôt que de replier le titre mot à mot.
                            .flex_grow(1.0)
                            .text_role(typography::SECTION_HEADER, cx)
                            .text_color(t.fg)
                            .child(s.title),
                    )
                    .children(legend),
            )
            .child(chart)
            .child(
                div()
                    .mt(px(6.0))
                    .flex()
                    .justify_between()
                    .text_role(typography::CAPTION.tabular(), cx)
                    .text_color(t.fg_faint)
                    .children(s.ticks.into_iter().map(|tick| div().child(tick))),
            )
            .children(details)
            .into_any_element()
    }

    /// Les chiffres, le calendrier et les graphiques ; `reading` (une lecture attendue, voir
    /// [`reading_label`]) : la même mise en page avec des squelettes à la place des valeurs.
    fn activity(
        &self,
        data: &[ProviderActivity],
        engines: &[EngineDescriptor],
        sources: &[SourceUsage],
        reading: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.tokens();
        let loading = reading.is_some();
        let data = if loading { &[][..] } else { data };
        let now = inser_agents::now_ms();
        let today = local_day(now, &LocalZone);
        let only = self.only.as_deref();
        let days = merge_days(data, only);
        let f = figures(data, only, &days, today);
        // Les graphiques n'ont qu'une couleur par fournisseur qui a travaillé sur l'année.
        let charted: Vec<&ProviderActivity> = select_providers(data, only).into_iter().filter(|p| !p.days.is_empty()).collect();
        let names: Vec<String> = charted.iter().map(|p| provider_label(Some(&p.provider), engines)).collect();
        let providers: Vec<String> = charted.iter().map(|p| p.provider.clone()).collect();
        let metric = heat_metric(self.store.read(cx).usage_prefs.heat);

        let note = cost_note(&f, sources);
        let card = div()
            .rounded(px(12.0))
            .bg(t.group)
            .px(px(14.0))
            .py(px(12.0))
            .child(if loading {
                text_skeleton("usage-cost-note-skeleton", relative(0.6), leading::ROW_PX, cx).mb(px(10.0)).into_any_element()
            } else {
                div().mb(px(10.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(note.clone()).into_any_element()
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    // 12 px : les six chiffres (104 px au moins) tiennent sur la largeur de la page.
                    .gap(px(12.0))
                    .child(figure("usage-figure-Tours", tr("Turns", "Tours"), (!loading).then(|| count(f.turns)), None, cx))
                    .child(figure("usage-figure-Tâches", tr("Tasks", "Tâches"), (!loading).then(|| count(f.tasks)), None, cx))
                    .child(figure(
                        "usage-figure-Tokens", "Tokens",
                        (!loading).then(|| compact(f.tokens as f64)), Some(plural(f.tokens, "token")), cx,
                    ))
                    .child(figure(
                        if f.partial { "usage-figure-Coût API · partiel" } else { "usage-figure-Coût API" },
                        if f.partial { tr("API equiv. · partial", "Équiv. API · partiel") } else { tr("API equivalent", "Équiv. API") },
                        (!loading).then(|| if f.tokens == 0 && f.cost.is_none() { "—".into() } else { amount(f.cost, f.estimated) }),
                        Some(note),
                        cx,
                    ))
                    .child(figure(
                        "usage-figure-Série en cours", tr("Current streak", "Série en cours"),
                        (!loading).then(|| plural(f.current as u64, tr("day", "jour"))), None, cx,
                    ))
                    .child(figure(
                        "usage-figure-Meilleure série", tr("Longest streak", "Meilleure série"),
                        (!loading).then(|| plural(f.longest as u64, tr("day", "jour"))), None, cx,
                    )),
            )
            .when(!loading && !sources.is_empty(), |d| d.child(
                div()
                    .mt(px(12.0))
                    .pt(px(8.0))
                    .border_t_1()
                    .border_color(t.hairline)
                    .text_role(typography::DESCRIPTION.tabular(), cx)
                    .text_color(t.fg_muted)
                    .children(sources.iter().map(|source| div().child(source_text(source)))),
            ));
        let calendar = self.calendar(&days, today, metric, &charted, &names, loading, cx);
        let tokens = self.stacked(
            Stacked {
                key: "usage-tokens-30",
                title: tr("Tokens over 30 days", "Tokens sur 30 jours"),
                columns: tokens_by_day(&charted, today),
                of: tr("of the last 30 days", "des 30 jours"),
                ticks: vec![day_short(today - 29), day_short(today - 15), tr("Today", "Aujourd'hui").into()],
                head: tr("Day", "Jour"),
                tokens: true,
            },
            &names,
            &providers,
            loading,
            cx,
        );
        let hours = self.stacked(
            Stacked {
                key: "usage-hours",
                title: tr("Turns by hour of day", "Tours par heure de la journée"),
                columns: turns_by_hour(&charted),
                of: tr("of turns", "des tours"),
                ticks: [tr("00:00", "0 h"), tr("06:00", "6 h"), tr("12:00", "12 h"), tr("18:00", "18 h"), tr("23:00", "23 h")].map(String::from).to_vec(),
                head: tr("Hour", "Heure"),
                tokens: false,
            },
            &names,
            &providers,
            loading,
            cx,
        );
        // En lecture, le bloc entier dit ce qui se lit (nom accessible) : ni zéro ni « Aucun tour ».
        div()
            .id("usage-activity-figures")
            .when_some(reading, |d, label| d.role(Role::Status).aria_label(label))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(card)
            .child(calendar)
            .child(div().flex().flex_wrap().gap(px(16.0)).child(tokens).child(hours))
            .into_any_element()
    }
}

impl Render for UsageActivityPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let local = self.store.read(cx).usage_prefs.local;
        let engines = self.store.read(cx).settings_engines().to_vec();
        let a = self.activity.read(cx);
        let journal = a.journal.clone();
        let bash = a.bash.clone();
        let history = a.local.clone();
        let kernel = journal.read.data.as_deref().unwrap_or_default();
        let journal_data = merge_providers(kernel, bash.read.data.as_deref().unwrap_or_default());
        let sources = sources(kernel, &bash.providers, if local { &history.providers } else { &[] }, self.only.as_deref());
        let data = if local {
            merge_providers(&journal_data, history.read.data.as_deref().unwrap_or_default())
        } else {
            journal_data.clone()
        };

        let this = cx.entity();
        let history_label = tr("Include local history", "Inclure les historiques locaux");
        let switch = toggle_named("agents-usage-local", history_label, local, false, None, move |on, _, cx| this.update(cx, |p, cx| p.set_local(on, cx)), cx);
        let mut rows: Vec<AnyElement> = vec![
            row()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(div().text_color(t.fg).child(history_label))
                        .child(div().mt(px(2.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(
                            tr(
                                "Add standalone Codex and Claude Code sessions from this machine to both views. Message content stays out of the cache.",
                                "Ajoute aux deux vues les sessions Codex et Claude Code lancées à part sur cette machine. Le cache exclut le contenu des messages.",
                            ),
                        )),
                )
                .child(switch)
                .into_any_element(),
        ];
        if let Some(error) = &bash.read.error {
            let act = self.activity.clone();
            rows.push(failed("usage-bash-retry", tr("Bash activity unavailable", "Activité Bash indisponible"), error, move |_, _, cx| act.update(cx, |a, cx| a.load_journal(true, cx)).detach(), cx));
        }
        let warnings = bash.warnings.iter().chain(history.warnings.iter().filter(|_| local));
        for (i, w) in warnings.enumerate() {
            rows.push(
                row()
                    .min_h(px(40.0))
                    .child(div().flex_none().text_color(t.diag_warning).child(Icon::new(Lucide::TriangleAlert).with_size(px(14.0))))
                    .child(
                        div()
                            .id(("usage-local-warning", i))
                            .role(gpui_kit::Role::Label)
                            .aria_label(w.clone())
                            .min_w_0()
                            .flex_1()
                            .text_role(typography::LABEL, cx)
                            .text_color(t.diag_warning)
                            .child(w.clone()),
                    )
                    .into_any_element(),
            );
        }
        if local && let Some(e) = &history.read.error {
            let act = self.activity.clone();
            rows.push(failed("usage-local-retry", tr("Could not read local history", "Historiques locaux illisibles"), e, move |_, _, cx| act.update(cx, |a, cx| a.load_local(true, cx)).detach(), cx));
        }

        let mut col = div().flex().flex_col();
        if journal.unsupported {
            col = col.child(info_box(
                prose(&[(tr("Kernel activity unavailable with this version (", "Activité Kernel indisponible avec cette version ("), false), ("harness_activity", true), (").", false)], cx),
                None,
                cx,
            ));
        }
        if let Some(e) = &journal.read.error {
            let act = self.activity.clone();
            col = col.child(div().mb(px(16.0)).child(group(
                [failed("usage-journal-retry", tr("Activity request rejected", "Lecture de l'activité refusée"), e, move |_, _, cx| act.update(cx, |a, cx| a.load_journal(true, cx)).detach(), cx)],
                cx,
            )));
        }
        let reading = reading_label(&journal, local, &history);
        if reading.is_some() || !data.is_empty() || journal.read.data.is_some() {
            col = col.child(self.activity(&data, &engines, &sources, reading, cx));
        }
        let body = col.into_any_element();

        // Journal sans tour et historiques locaux éteints : des zéros partout, dits ici pour ne
        // pas passer pour une panne (l'interrupteur reste au choix de l'utilisateur).
        let empty_hint = journal_empty_hint(journal.read.data.as_ref().map(|_| journal_data.as_slice()), self.only.as_deref(), local)
            .then_some(tr(
                "This log has no turns yet. Use the switch below to include Codex and Claude Code sessions run outside the harness.",
                "Ce journal ne contient encore aucun tour. L'interrupteur juste en dessous compte aussi les sessions Codex et Claude Code lancées hors du harness.",
            ));
        div()
            .child(div().mb(px(12.0)).text_role(typography::LABEL, cx).text_color(t.fg_muted).child(if local {
                tr("Kernel, Bash and standalone CLI sessions across all accounts of the selected providers.", "Sessions Kernel, Bash et CLI locales, tous comptes des fournisseurs sélectionnés confondus.")
            } else {
                tr("Kernel and Bash sessions across all accounts of the selected providers.", "Sessions Kernel et Bash, tous comptes des fournisseurs sélectionnés confondus.")
            }))
            .when_some(empty_hint, |d, hint| {
                d.child(
                    div()
                        .id("usage-journal-empty")
                        .role(gpui_kit::Role::Label)
                        .aria_label(hint)
                        .mb(px(12.0))
                        .text_role(typography::LABEL, cx)
                        .text_color(t.fg_muted)
                        .child(hint),
                )
            })
            .child(div().mb(px(16.0)).child(group(rows, cx)))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::DayActivity;
    use inser_agents::settings::usage_activity_store::ActivityRead;

    fn provider(name: &str, days: &[(i64, u64, u64)], cost: Option<f64>, complete: bool) -> ProviderActivity {
        ProviderActivity {
            provider: name.into(),
            tasks: days.len() as u64,
            days: days.iter().map(|&(day, turns, tokens)| DayActivity { day, turns, tokens }).collect(),
            hours: vec![0; 24],
            cost_usd: cost,
            cost_complete: complete,
            cost_estimated: false,
        }
    }

    #[test]
    fn chiffres_et_note_de_cout() {
        let data = vec![provider("claude", &[(100, 3, 1000), (101, 2, 500)], Some(1.5), true), provider("chatgpt", &[(101, 1, 10)], None, false)];
        let days = merge_days(&data, None);
        let f = figures(&data, None, &days, 101);
        assert_eq!((f.turns, f.tasks, f.tokens), (6, 3, 1510));
        assert_eq!((f.current, f.longest), (2, 2));
        assert!(f.partial);
        assert!(cost_note(&f, &[]).contains("Partial total"));
        let usage = SourceUsage { name: "Local Codex", estimated: true, reference: true, ..SourceUsage::default() };
        let note = cost_note(&f, &[usage]);
        assert!(note.contains("Standard reference rate") && note.contains("2026-12-21"));
        let kernel = SourceUsage { name: "Kernel", estimated: true, reference: true, ..SourceUsage::default() };
        let note = cost_note(&f, &[kernel]);
        assert!(note.contains("Standard reference rate") && note.contains("2026-12-21"));
        assert!(note.contains("Unsupported tiers stay unpriced"));
        // Un onglet restreint au fournisseur.
        let only = merge_days(&data, Some("claude"));
        let f = figures(&data, Some("claude"), &only, 101);
        assert_eq!((f.turns, f.partial), (5, false));
        let none = figures(&[], None, &BTreeMap::new(), 101);
        assert!(cost_note(&none, &[]).contains("No token usage recorded."));
    }

    #[test]
    fn source_rows_distinguish_partial_missing_free_and_small_estimates() {
        let row = SourceUsage {
            name: "Bash", tokens: 1000, priced: Some(900), cost: Some(0.001), estimated: true, reference: true,
        };
        assert_eq!(source_text(&row), "Bash · 1,000 tokens · ≈ $0.001 · 100 unpriced tokens");
        assert!(source_text(&SourceUsage { priced: None, ..row }).contains("coverage unknown"));
        assert_eq!(amount(None, false), "Unpriced");
        assert_eq!(amount(Some(0.0), false), "$0");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(amount(None, false), "Sans prix");
            assert!(source_text(&row).contains("100 tokens sans prix"));
        });
    }

    #[test]
    fn resume_et_info_bulle_des_barres() {
        let fmt = |n: u64| plural(n, "turn");
        let cols = vec![
            Column { key: 0, label: "00:00 – 01:00".into(), values: vec![1, 0] },
            Column { key: 1, label: "01:00 – 02:00".into(), values: vec![2, 3] },
        ];
        assert_eq!(stacked_summary("Turns per hour", &cols, &fmt), "Turns per hour: 6 turns total, peak 5 turns (01:00 – 02:00)");
        assert_eq!(stacked_summary("Turns per hour", &[], &fmt), "Turns per hour: no data");
        let names = vec!["Claude".to_string(), "Codex".to_string()];
        let tip = stacked_tip(&cols[1], 5, 6, &names, "of turns", &fmt);
        assert_eq!(tip, "01:00 – 02:00: 5 turns\nClaude: 2 turns\nCodex: 3 turns\n83% of turns");
        // Un seul fournisseur : pas de détail par fournisseur.
        let tip = stacked_tip(&cols[0], 1, 6, &names[..1], "of turns", &fmt);
        assert_eq!(tip, "00:00 – 01:00: 1 turn\n17% of turns");
    }

    #[test]
    fn carte_d_info_bulle_des_barres_et_du_calendrier() {
        let fmt = |n: u64| plural(n, "turn");
        let cols = [
            Column { key: 0, label: "00:00 – 01:00".into(), values: vec![1, 0] },
            Column { key: 1, label: "01:00 – 02:00".into(), values: vec![2, 3] },
            Column { key: 2, label: "02:00 – 03:00".into(), values: vec![0, 0] },
        ];
        let names = vec!["Claude".to_string(), "ChatGPT".to_string()];
        let providers = vec!["claude".to_string(), "chatgpt".to_string()];
        let row = |p: &str, n: &str, v: &str| TipRow { provider: Some(p.into()), name: n.into(), value: v.into() };
        // Deux fournisseurs : une ligne chacun, le total, la part.
        assert_eq!(
            stacked_card(&cols[1], 5, 6, &names, &providers, "of turns", &fmt),
            ChartTip {
                title: "01:00 – 02:00".into(),
                rows: vec![row("claude", "Claude", "2 turns"), row("chatgpt", "ChatGPT", "3 turns")],
                total: Some("5 turns".into()),
                note: Some("83% of turns".into()),
            }
        );
        // Un seul non nul : sa ligne, sans total.
        let one = stacked_card(&cols[0], 1, 6, &names, &providers, "of turns", &fmt);
        assert_eq!((one.rows, one.total), (vec![row("claude", "Claude", "1 turn")], None));
        // Rien : le total à zéro, sans part.
        let none = stacked_card(&cols[2], 0, 6, &names, &providers, "of turns", &fmt);
        assert_eq!((none.rows.len(), none.total.as_deref(), none.note), (0, Some("0 turns"), None));

        let data = [provider("claude", &[(100, 3, 1000)], None, true), provider("chatgpt", &[(100, 1, 10), (101, 2, 20)], None, true)];
        let charted: Vec<&ProviderActivity> = data.iter().collect();
        let day = calendar_card(100, HeatMetric::Turns, &charted, &names);
        assert_eq!(day.rows, vec![row("claude", "Claude", "3 turns"), row("chatgpt", "ChatGPT", "1 turn")]);
        assert_eq!(day.total.as_deref(), Some("4 turns"));
        let alone = calendar_card(101, HeatMetric::Tokens, &charted, &names);
        assert_eq!((alone.rows.len(), alone.total), (1, None));
        let empty = calendar_card(102, HeatMetric::Turns, &charted, &names);
        assert_eq!((empty.rows.len(), empty.note.as_deref()), (0, Some("No activity")));
    }

    #[test]
    fn lecture_en_cours_squelette_jamais_de_zeros() {
        let read = |data: bool, error: bool, loading: bool| ActivityRead {
            data: data.then(Vec::new),
            error: error.then(|| "refus".to_string()),
            loading,
            at: None,
        };
        let journal = |data, error| JournalActivity { read: read(data, error, !data && !error), unsupported: false };
        let local = |data, error, loading| LocalActivityRead { read: read(data, error, loading), ..LocalActivityRead::default() };
        // Journal pas encore lu : lecture de l'activité.
        assert_eq!(reading_label(&journal(false, false), false, &local(false, false, false)), Some("Loading activity…"));
        // Journal refusé, rien de lu : le refus parle, pas de squelette.
        assert_eq!(reading_label(&journal(false, true), true, &local(false, false, true)), None);
        // Historiques demandés, lecture en cours ou pas encore partie : squelette.
        assert_eq!(reading_label(&journal(true, false), true, &local(false, false, true)), Some("Loading local history…"));
        assert_eq!(reading_label(&journal(true, false), true, &local(false, false, false)), Some("Loading local history…"));
        // Lecture locale en échec pendant le squelette : les chiffres du journal reviennent, le refus à côté.
        assert_eq!(reading_label(&journal(true, false), true, &local(false, true, false)), None);
        // Relecture avec des chiffres déjà là : pas de squelette.
        assert_eq!(reading_label(&journal(true, false), true, &local(true, false, true)), None);
        assert_eq!(reading_label(&journal(true, false), false, &local(false, false, false)), None);
        // Harness sans `harness_activity` : son encadré, pas de squelette.
        assert_eq!(reading_label(&JournalActivity { unsupported: true, ..journal(false, false) }, false, &local(false, false, false)), None);
    }
}
