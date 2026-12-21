//! Page « Forfait et usage » (`settings/UsagePage.tsx`, lot 5, AC-5.1) : « Tous les comptes » puis
//! un onglet par fournisseur dont un compte d'abonnement est connecté (les compteurs du pied,
//! `usage[key]`, `harness_account`), avec le nombre de ses comptes s'il en a plusieurs ; en tête les forfaits et leurs fenêtres de quota, puis l'activité de l'année
//! (`harness_activity`, [`UsageActivityPanel`]), et enfin le détail coût et tokens
//! (`harness_usage_summary`) seulement quand le harness le propose. Un onglet restreint
//! l'activité à son fournisseur. Chaque estimation est signalée.

use inser_ui::control::{Control, ControlStyle as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window, div, px, relative,
};
use inser_agents::harness::{EngineDescriptor, UsageSummary};
use inser_agents::settings::page_models::{meter_label, meter_name};
use inser_agents::settings::page_text::prorata;
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::settings::usage_activity_store::UsageActivityStore;
use inser_agents::store::{AgentsStore, HarnessLink};
use inser_agents::usage::{Meter, UsageSlot, clock_label, meter_shown, meters_of, unknown_reason};
use inser_agents::usage_activity::{count, plural};
use inser_agents::usage_summary::{
    Range, UsageBreakdown, UsageMetric, UsagePeriod, UsageResolution, UsageTotals, attribute, by_model, by_provider, by_time,
    catalog_owners, empty_text, format_metric, format_tokens, include_history, is_empty, price_date, local_series, metric_value, model_label,
    only_provider, point_label, provider_icon_key, provider_label, resolution_of, totals as totals_of, unpriced_note,
    usage_metrics, usage_periods,
};
use inser_agents::zone::LocalZone;
use inser_agents_ui::widgets::provider_icon::provider_icon;
use inser_agents_ui::widgets::settings_ui::{Button, Tone, failed, group, page_head, pending, row, section, tag};
use inser_agents_ui::widgets::status::{NOW_EVERY, tick_every};
use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::{Lucide, focus_ring, skeleton, tooltip};
use inser_ui::typography::{self, Typography as _};

use super::usage_activity::{ChartTip, TIP_DELAY, TipRow, UsageActivityPanel, chart_tooltip, column_hover, info_box};
use crate::controls::segmented;
use crate::roles;
use crate::widgets::usage_windows::usage_windows;

fn unpriced_tip() -> &'static str {
    tr(
        "A model, service tier or token breakdown is missing or unsupported. These tokens are excluded from the dollar total.",
        "Modèle, niveau de service ou détail des tokens absent ou non pris en charge. Ces tokens sont exclus du total en dollars.",
    )
}

fn period_text(p: UsagePeriod) -> &'static str {
    match p {
        UsagePeriod::Day => tr("over 24 hours", "sur 24 heures"),
        UsagePeriod::Week => tr("over 7 days", "sur 7 jours"),
        UsagePeriod::Month => tr("over 30 days", "sur 30 jours"),
        UsagePeriod::Quarter => tr("over 90 days", "sur 90 jours"),
    }
}

// ---------- logique de la vue (pure) ----------

/// Les comptes montrés en onglets : ceux dont le compteur est lu et connecté.
pub fn shown_tabs(meters: &[Meter], usage: &std::collections::HashMap<String, UsageSlot>) -> Vec<Meter> {
    meters.iter().filter(|m| meter_shown(usage.get(&m.key))).cloned().collect()
}

/// L'onglet d'un fournisseur : ses comptes montrés, dans l'ordre des compteurs (jamais vide).
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderTab {
    pub provider: String,
    pub meters: Vec<Meter>,
}

impl ProviderTab {
    /// Ce que le choix de l'onglet retient : la clé de son premier compte.
    pub fn key(&self) -> &str {
        self.meters.first().map_or("all", |m| m.key.as_str())
    }
}

/// Un onglet par fournisseur, à la place de son premier compte (comme les pastilles du pied).
pub fn provider_tabs(shown: &[Meter], engines: &[EngineDescriptor]) -> Vec<ProviderTab> {
    let mut tabs: Vec<ProviderTab> = Vec::new();
    for meter in shown {
        let Some(engine) = engines.iter().find(|e| e.id == meter.engine) else { continue };
        match tabs.iter_mut().find(|t| t.provider == engine.provider) {
            Some(t) if t.meters.iter().any(|m| m.key == meter.key) => {}
            Some(t) => t.meters.push(meter.clone()),
            None => tabs.push(ProviderTab { provider: engine.provider.clone(), meters: vec![meter.clone()] }),
        }
    }
    tabs
}

/// L'onglet retenu : celui du compte `tab`, s'il est encore montré (sinon « Tous les comptes »,
/// le choix reste). La carte du pied et la fiche de session retiennent un compte précis.
pub fn active_tab<'a>(tabs: &'a [ProviderTab], tab: &str) -> Option<&'a ProviderTab> {
    tabs.iter().find(|t| t.meters.iter().any(|m| m.key == tab))
}

/// L'aide de la page : hors ligne, lecture, ou « N comptes d'abonnement connectés · lus à 14:02 ».
pub fn usage_help(ready: bool, reading: bool, connected: usize, read_at: i64, now: i64) -> String {
    if !ready {
        return tr("Plans, quota windows and account activity.", "Forfaits, fenêtres de quota et activité des comptes.").into();
    }
    if reading {
        return tr("Loading accounts…", "Lecture des comptes…").into();
    }
    let plural = if connected > 1 || (connected == 0 && !is_fr()) { "s" } else { "" };
    let at = if read_at > 0 { tr_format!(" · checked at {}", " · lu{plural} à {}", clock_label(read_at, now)) } else { String::new() };
    tr_format!("{connected} subscription account{plural} connected{at}", "{connected} compte{plural} d'abonnement connecté{plural}{at}")
}

/// Les intitulés de section de la page (les `h2` de l'original), dans l'ordre.
pub fn section_titles(ready: bool, account: bool, history: Option<&UsageSummary>, history_error: bool, unsupported: bool) -> Vec<&'static str> {
    if !ready {
        return vec![];
    }
    let mut out = vec![if account { tr("Plan", "Forfait") } else { tr("Plans", "Forfaits") }, tr("Activity", "Activité")];
    if !unsupported && (history.is_some() || history_error) {
        out.push(tr("Cost and tokens", "Coût et tokens"));
        if history.is_some_and(|s| !is_empty(s)) {
            out.extend(["Total", tr("Providers", "Fournisseurs"), tr("Over time", "Dans le temps"), tr("Token types", "Types de tokens"), tr("Details", "Détail")]);
        }
    }
    out
}

/// L'onglet suivant au clavier (←/→ en boucle, Origine, Fin) ; `None` : touche ignorée.
pub fn tab_key(key: &str, index: usize, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match key {
        "right" => Some((index + 1) % len),
        "left" => Some((index + len - 1) % len),
        "home" => Some(0),
        "end" => Some(len - 1),
        _ => None,
    }
}

// ---------- vue ----------

pub struct UsagePage {
    store: Entity<AgentsStore>,
    activity: Entity<UsageActivityStore>,
    panel: Entity<UsageActivityPanel>,
    tabs_focus: FocusHandle,
    /// Ce qui a déjà déclenché une lecture : lien prêt, période, historiques locaux.
    seen: Option<(bool, UsagePeriod, bool)>,
    _tick: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl UsagePage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let activity = UsageActivityStore::global(cx);
        let panel = cx.new(|cx| UsageActivityPanel::new(None, window, cx));
        let subscriptions = vec![
            cx.observe(&store, |this, _, cx| {
                this.sync(cx);
                cx.notify();
            }),
            cx.observe(&activity, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            store,
            activity,
            panel,
            tabs_focus: cx.focus_handle().tab_stop(true),
            seen: None,
            _tick: tick_every(NOW_EVERY, cx),
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    /// À l'ouverture et quand le lien revient : comptes, activité du journal, détail ; la période
    /// changée relit le détail ; les historiques locaux seulement sur demande (choix retenu).
    fn sync(&mut self, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        let ready = s.link == HarnessLink::Ready;
        let now = (ready, s.usage_prefs.period, s.usage_prefs.local);
        let before = self.seen.replace(now);
        if !ready || before == Some(now) {
            self.sync_only(cx);
            return;
        }
        let was_ready = before.is_some_and(|b| b.0);
        let (store, activity) = (self.store.clone(), self.activity.clone());
        cx.defer(move |cx| {
            if !was_ready {
                store.update(cx, |s, cx| s.load_meters(false, cx)).detach();
                activity.update(cx, |a, cx| a.load_journal(false, cx)).detach();
            }
            if !was_ready || before.is_some_and(|b| b.1 != now.1) {
                store.update(cx, |s, cx| s.load_usage_summary(false, cx)).detach();
            }
            if now.2 && (!was_ready || before.is_some_and(|b| !b.2)) {
                activity.update(cx, |a, cx| a.load_local(false, cx)).detach();
            }
        });
        self.sync_only(cx);
    }

    /// Le fournisseur de l'onglet choisi passe au panneau d'activité.
    fn sync_only(&mut self, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        let meters = meters_of(s.settings_engines(), &s.meter_accounts);
        let tabs = provider_tabs(&shown_tabs(&meters, &s.usage), s.settings_engines());
        let only = active_tab(&tabs, &s.usage_prefs.tab).map(|t| t.provider.clone());
        self.panel.update(cx, |p, cx| p.set_only(only, cx));
    }

    fn busy(&self, meters: &[Meter], cx: &App) -> bool {
        let s = self.store.read(cx);
        let a = self.activity.read(cx);
        meters.iter().any(|m| s.usage.get(&m.key).is_some_and(|u| u.loading))
            || a.journal.read.loading
            || a.local.read.loading
            || s.usage_history.loading
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        let unsupported = s.usage_history.unsupported;
        let local = s.usage_prefs.local;
        self.store.update(cx, |s, cx| {
            s.load_meters(true, cx).detach();
            if !unsupported {
                s.load_usage_summary(true, cx).detach();
            }
        });
        self.activity.update(cx, |a, cx| {
            a.load_journal(true, cx).detach();
            if local {
                a.load_local(true, cx).detach();
            }
        });
    }

    fn set_tab(&mut self, tab: String, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.set_usage_prefs(|p| p.tab = tab, cx));
    }

    /// « Tous les comptes » puis un onglet par fournisseur, sur une seule ligne : son nom, et le
    /// nombre de ses comptes dès deux. Chaque compte et son origine : en info-bulle et dans le nom
    /// accessible ; le forfait est sur la carte.
    fn account_tabs(&self, tabs: &[ProviderTab], active: &str, engines: &[EngineDescriptor], cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let usage = self.store.read(cx).usage.clone();
        let mut keys = vec!["all".to_string()];
        keys.extend(tabs.iter().map(|t| t.key().to_string()));
        let key_list = keys.clone();
        let current = active.to_string();
        div()
            .id("agents-usage-tabs")
            .role(gpui_kit::Role::TabList)
            .track_focus(&self.tabs_focus)
            .focus_visible(move |s| s.shadow(vec![focus_ring(t.accent)]))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                let index = key_list.iter().position(|k| *k == current).unwrap_or(0);
                if let Some(next) = tab_key(e.keystroke.key.as_str(), index, key_list.len()) {
                    cx.stop_propagation();
                    let tab = key_list[next].clone();
                    this.set_tab(tab, cx);
                }
            }))
            .flex()
            .min_w_0()
            .gap(px(2.0))
            .rounded(px(10.0))
            .bg(t.group)
            .p(px(3.0))
            .children(keys.into_iter().map(|key| {
                let group = tabs.iter().find(|t| t.key() == key);
                let meter = group.and_then(|t| t.meters.first());
                let engine_of = |m: &Meter| engines.iter().find(|e| e.id == m.engine);
                let all = || tr("All accounts", "Tous les comptes").to_string();
                let name = meter.map_or_else(all, |m| engine_of(m).map_or_else(|| m.key.clone(), |e| e.provider_name.clone()));
                let label = group.map_or_else(all, |t| {
                    let line = |m: &Meter| meter_label(m, engine_of(m), usage.get(&m.key).and_then(|u| u.view.as_ref()));
                    t.meters.iter().map(line).collect::<Vec<_>>().join("\n")
                });
                let tip = group.is_some().then(|| label.clone());
                let selected = key == active;
                let count = group.map(|t| t.meters.len()).filter(|n| *n > 1).map(|n| n.to_string());
                let fg = if selected { t.fg } else { t.fg_muted };
                let tab = key.clone();
                div()
                    .id(ElementId::Name(format!("usage-tab-{key}").into()))
                    .role(gpui_kit::Role::Tab)
                    .aria_label(name.clone())
                    .when(group.is_some(), |d| d.aria_description(label.clone()))
                    .aria_selected(selected)
                    .flex()
                    .control(Control::LG, (26.0, 7.0), cx)
                    .min_w_0()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(10.0))
                    .text_role(typography::TAB, cx)
                    .cursor_pointer()
                    .when(selected, |d| d.bg(t.fills().selected).text_color(t.fg))
                    .when(!selected, |d| d.text_color(t.fg_muted).hover(move |s| s.bg(t.group_hover).text_color(t.fg)))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        w.focus(&this.tabs_focus, cx);
                        this.set_tab(tab.clone(), cx);
                    }))
                    .when_some(tip, |d, tip| d.tooltip(move |w, cx| tooltip(tip.clone(), w, cx)))
                    .when_some(meter, |d, m| d.child(provider_icon(&m.engine, 13.0, fg, cx)))
                    .child(div().max_w(px(192.0)).truncate().child(name))
                    .when_some(count, |d, n| d.child(tag(n, cx)))
            }))
            .into_any_element()
    }

    /// Les fenêtres de quota des comptes de l'onglet, ou leur absence.
    fn plans(&self, meters: &[Meter], shown: &[Meter], engines: &[EngineDescriptor], cx: &mut Context<Self>) -> AnyElement {
        let usage = self.store.read(cx).usage.clone();
        let reading = meters.iter().any(|m| usage.get(&m.key).and_then(|u| u.at).is_none());
        if shown.is_empty() {
            if reading {
                return group([pending(tr("Loading accounts…", "Lecture des comptes…"), cx)], cx).into_any_element();
            }
            let store = self.store.clone();
            return info_box(
                tr(
                    "No subscription accounts connected. Quota windows are available for Claude, ChatGPT and Grok plans only. API keys have no quota windows.",
                    "Aucun compte d'abonnement connecté : les fenêtres de quota viennent des forfaits Claude, ChatGPT ou Grok, pas des clés d'API.",
                ),
                Some(
                    Button::new("usage-to-engines")
                        .tone(Tone::Ghost)
                        .icon(Lucide::ArrowUpRight)
                        .label("Agents")
                        .on_click(move |_, _, cx| store.update(cx, |s, cx| s.show_settings_page(SettingsPage::Named(NamedPage::Engines), cx)))
                        .into_any_element(),
                ),
                cx,
            );
        }
        let now = inser_agents::now_ms();
        div()
            .flex()
            .flex_wrap()
            .gap(px(12.0))
            .children(shown.iter().filter_map(|m| {
                let engine = engines.iter().find(|e| e.id == m.engine)?;
                let slot = usage.get(&m.key)?;
                Some(account_card(m, engine, slot, now, cx))
            }))
            .into_any_element()
    }

    /// Le détail coût et tokens : en-tête avec période et mesure, provenance, puis les chiffres.
    /// Sur l'onglet d'un compte (`only`), seulement son fournisseur ; une tranche sans fournisseur
    /// n'y entre que rattachée par le catalogue des moteurs ([`attribute`]). Première lecture : des
    /// squelettes aux mesures des chiffres attendus.
    fn history(&self, engines: &[EngineDescriptor], only: Option<&str>, only_name: Option<&str>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let history = s.usage_history.clone();
        let prefs = s.usage_prefs.clone();
        let owners = catalog_owners(&s.models, engines);
        let activity = self.activity.read(cx);
        let summary = history.summary.as_ref().map(|sm| {
            let mut merged = attribute(sm, &owners);
            include_history(&mut merged, &activity.bash.providers);
            if prefs.local {
                include_history(&mut merged, &activity.local.providers);
            }
            only_provider(&merged, only)
        });
        let shown = summary.as_ref().filter(|s| !is_empty(s));
        let pending_sources = (activity.bash.read.loading && activity.bash.read.data.is_none())
            || (prefs.local && activity.local.read.data.is_none() && activity.local.read.error.is_none());
        let reading = (history.summary.is_none() && history.error.is_none()) || pending_sources;
        let store = self.store.clone();
        let store2 = self.store.clone();
        let aside = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap_x(px(12.0))
            .gap_y(px(4.0))
            .when_some(only_name, |d, name| d.child(div().text_color(t.fg_faint).child(tr_format!("provider {name}", "fournisseur {name}"))))
            .child(choice(
                tr("Period", "Période"),
                "usage-period",
                &prefs.period,
                usage_periods().iter().map(|p| (p.value, SharedString::from(p.label))).collect(),
                move |period, _, cx| store.update(cx, |s, cx| s.set_usage_prefs(|p| p.period = period, cx)),
                cx,
            ))
            .child(choice(
                tr("Metric", "Mesure"),
                "usage-metric",
                &prefs.metric,
                usage_metrics().iter().map(|(m, l)| (*m, SharedString::from(*l))).collect(),
                move |metric, _, cx| store2.update(cx, |s, cx| s.set_usage_prefs(|p| p.metric = metric, cx)),
                cx,
            ))
            .into_any_element();
        let mut content = div().child(
            div()
                .text_role(typography::DESCRIPTION, cx)
                .text_color(t.fg_muted)
                .child(provenance(history.summary.as_ref().map(|s| s.prices_as_of.as_str()), prefs.local)),
        );
        if let Some(error) = &history.error {
            let store = self.store.clone();
            content = content.child(div().mt(px(12.0)).child(group(
                [failed("usage-history-retry", tr("Usage request rejected", "Lecture de l'usage refusée"), error, move |_, _, cx| store.update(cx, |s, cx| s.load_usage_summary(true, cx)).detach(), cx)],
                cx,
            )));
        }
        if !reading && summary.is_some() && shown.is_none() {
            content = content.child(div().mt(px(12.0)).child(group([pending(empty_text(only_name), cx)], cx)));
        }
        let mut out = vec![section("agents-usage-detail", tr("Cost and tokens", "Coût et tokens"), Some(aside), false, content, cx).into_any_element()];
        // Les chiffres lus restent pendant la relecture d'une autre période : ils disent la leur.
        if let Some(summary) = shown.filter(|_| !pending_sources) {
            out.extend(self.figures(summary, history.period.unwrap_or(prefs.period), prefs.metric, prefs.breakdown, engines, cx));
        } else if reading {
            out.extend(figures_skeleton(prefs.period, cx));
        }
        out
    }

    fn figures(
        &self,
        summary: &UsageSummary,
        period: UsagePeriod,
        metric: UsageMetric,
        breakdown: UsageBreakdown,
        engines: &[EngineDescriptor],
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let now = inser_agents::now_ms();
        let zone = LocalZone;
        let resolution = resolution_of(period);
        let total = totals_of(&summary.buckets);
        let providers = by_provider(summary, metric);
        let range = Range { since_ms: summary.since_ms, until_ms: summary.until_ms };
        let series = local_series(&summary.buckets, resolution, range, &zone);
        // La même série par fournisseur (mêmes points), pour l'info-bulle de chaque barre.
        let by_provider_series: Vec<(Option<String>, String, Vec<UsageTotals>)> = providers
            .iter()
            .map(|p| {
                let own: Vec<_> = summary.buckets.iter().filter(|b| b.provider == p.provider).cloned().collect();
                let totals = local_series(&own, resolution, range, &zone).into_iter().map(|pt| pt.totals).collect();
                (p.provider.clone(), provider_label(p.provider.as_deref(), engines), totals)
            })
            .collect();
        let period_sum: f64 = series.iter().map(|p| metric_value(&p.totals, metric)).sum();
        let models = by_model(&summary.buckets, metric);
        let unit = if resolution == UsageResolution::Hour { tr("By hour", "Par heure") } else { tr("By day", "Par jour") };
        let cost = metric == UsageMetric::Cost;

        // Total.
        let tokens = || {
            if total.tokens < 1_000 { plural(total.tokens, "token") } else { format!("{} tokens", format_tokens(total.tokens as f64)) }
        };
        let mut sub = div().mt(px(2.0)).text_role(typography::DESCRIPTION.tabular(), cx).text_color(t.fg_muted).child(if cost {
            tokens()
        } else {
            tr_format!("{} API equivalent", "{} en équivalent API", format_metric(&total, UsageMetric::Cost))
        });
        if total.unpriced_tokens > 0 {
            let priced = count(total.tokens.saturating_sub(total.unpriced_tokens));
            sub = sub.child(tr_format!(" · {priced} priced · ", " · {priced} tarifés · ")).child(
                div()
                    .id("usage-unpriced")
                    .role(gpui_kit::Role::Label)
                    .aria_label(unpriced_note(total.unpriced_tokens))
                    .text_color(t.diag_warning)
                    .tooltip(|w, cx| tooltip(unpriced_tip(), w, cx))
                    .child(unpriced_note(total.unpriced_tokens)),
            );
        }
        let total_card = div()
            .rounded(px(12.0))
            .bg(t.group)
            .px(px(14.0))
            .py(px(12.0))
            .when(cost, |d| d.child(
                div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(
                    if total.unpriced_tokens > 0 && total.unpriced_tokens < total.tokens {
                        tr("API equivalent · partial", "Équivalent API · partiel")
                    } else if total.estimated || total.proportional {
                        tr("Estimated API equivalent", "Équivalent API estimé")
                    } else {
                        tr("API equivalent", "Équivalent API")
                    },
                ),
            ))
            .child(
                div()
                    .id("usage-total")
                    .text_role(roles::FIGURE, cx)
                    .text_color(t.fg)
                    .when(cost && total.proportional, |d| d.tooltip(|w, cx| tooltip(prorata(), w, cx)))
                    // Un seul texte : deux enfants texte d'un `div` s'empileraient (« ≈ » au-dessus du montant).
                    .child(if cost { format_metric(&total, metric) } else { tokens() }),
            )
            .child(sub.flex().flex_wrap());

        // Fournisseurs.
        let provider_rows: Vec<AnyElement> = providers
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let icon: AnyElement = match &p.provider {
                    None => Icon::new(Lucide::CircleAlert).with_size(px(14.0)).text_color(t.fg_faint).into_any_element(),
                    Some(prov) => match provider_icon_key(Some(prov), engines) {
                        Some(key) => provider_icon(&key, 15.0, t.fg_soft, cx),
                        None => Icon::new(Lucide::Box).with_size(px(14.0)).text_color(t.fg_faint).into_any_element(),
                    },
                };
                row()
                    .child(div().flex().flex_none().size(px(22.0)).items_center().justify_center().text_color(t.fg_soft).child(icon))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .justify_between()
                                    .gap(px(12.0))
                                    .child(div().truncate().text_color(t.fg).child(provider_label(p.provider.as_deref(), engines)))
                                    .child(div().flex_none().text_color(t.fg).child(amount(&format!("prov-{i}"), &p.totals, metric, cx))),
                            )
                            .child(
                                div()
                                    .mt(px(6.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(share_bar(p.share, cx))
                                    .child(
                                        div()
                                            .w(px(38.0))
                                            .flex_none()
                                            .text_right()
                                            .text_role(typography::CAPTION.tabular(), cx)
                                            .text_color(t.fg_muted)
                                            .child(share_text(&p.totals, p.share, metric)),
                                    ),
                            )
                            .when_some(p.tasks, |d, n| {
                                d.child(
                                    div()
                                        .mt(px(2.0))
                                        .text_role(typography::CAPTION.tabular(), cx)
                                        .text_color(t.fg_faint)
                                        .child(plural(n, tr("task", "tâche"))),
                                )
                            }),
                    )
                    .into_any_element()
            })
            .collect();

        // Dans le temps.
        let max = series.iter().map(|p| metric_value(&p.totals, metric)).fold(0.0_f64, f64::max);
        let peak = series.iter().find(|p| max > 0.0 && metric_value(&p.totals, metric) == max);
        // Le résumé du graphique (`role="img"`, `aria-label`) : nombre de points et le maximum.
        let chart_summary = bars_summary(
            series.len(),
            resolution == UsageResolution::Hour,
            peak.map(|p| (format_metric(&p.totals, metric), point_label(p.start_ms, resolution, now, &zone))),
        );
        let bars = div()
            .rounded(px(12.0))
            .bg(t.group)
            .px(px(14.0))
            .pt(px(12.0))
            .pb(px(8.0))
            .child(
                div()
                    .id("usage-bars")
                    .role(Role::Image)
                    .aria_label(chart_summary)
                    .flex()
                    .h(px(96.0))
                    .items_end()
                    .gap(px(1.0))
                    .children(series.iter().enumerate().map(|(i, p)| {
                let value = metric_value(&p.totals, metric);
                let title = point_label(p.start_ms, resolution, now, &zone);
                let label = tr_format!("{title}: {}", "{title} : {}", format_metric(&p.totals, metric));
                let rows: Vec<(Option<String>, String, UsageTotals)> =
                    by_provider_series.iter().filter_map(|(prov, name, totals)| totals.get(i).map(|t| (prov.clone(), name.clone(), t.clone()))).collect();
                let card = time_tip(title, &rows, &p.totals, period_sum, metric);
                // Survol de la colonne : la barre passe en `fg` (`group-hover:bg-fg`).
                let col = SharedString::from(format!("usage-bar-{}", p.start_ms));
                let bar = div()
                    .w_full()
                    .rounded_t(px(2.0))
                    .when(value > 0.0, |d| d.bg(t.fg_muted))
                    .when(value <= 0.0, |d| d.bg(t.hairline))
                    .group_hover(col.clone(), move |s| s.bg(t.fg));
                let bar = if value > 0.0 && max > 0.0 { bar.h(relative(((value / max) as f32).max(0.02))) } else { bar.h(px(1.0)) };
                let hover = column_hover(&t);
                div()
                    .id(ElementId::Name(col.clone()))
                    .group(col)
                    .role(Role::Image)
                    .aria_label(label)
                    .flex()
                    .h_full()
                    .min_w_0()
                    .flex_1()
                    .items_end()
                    .rounded_t(px(2.0))
                    .hover(move |s| s.bg(hover))
                    .tooltip_show_delay(TIP_DELAY)
                    .tooltip(chart_tooltip(card))
                    .child(bar)
            })),
            )
            .child(
                div()
                    .mt(px(6.0))
                    .flex()
                    .justify_between()
                    .text_role(typography::CAPTION.tabular(), cx)
                    .text_color(t.fg_faint)
                    .child(series.first().map(|p| point_label(p.start_ms, resolution, now, &zone)).unwrap_or_default())
                    .child(series.last().map(|p| point_label(p.start_ms, resolution, now, &zone)).unwrap_or_default()),
            );

        // Conserver les identifiants historiques des infobulles indépendamment des libellés.
        let mut kinds = vec![
            ("type-Entrée", tr("Input", "Entrée"), total.input),
            ("type-Entrée lue en cache", tr("Cached input", "Entrée lue en cache"), total.cache_read),
            ("type-Écriture en cache", tr("Cache writes", "Écriture en cache"), total.cache_write.saturating_add(total.cache_write_long)),
            ("type-Sortie", tr("Output", "Sortie"), total.output),
        ];
        if total.unclassified > 0 {
            kinds.push(("type-unknown", tr("Unknown type", "Type inconnu"), total.unclassified));
        }
        let type_rows: Vec<AnyElement> = kinds
            .into_iter()
            .map(|(id, label, n)| {
                row()
                    .min_h(px(40.0))
                    .child(div().w(px(160.0)).flex_none().text_color(t.fg_soft).child(label))
                    .child(share_bar(if total.tokens > 0 { n as f64 / total.tokens as f64 } else { 0.0 }, cx))
                    .child(div().w(px(72.0)).flex_none().flex().justify_end().text_color(t.fg).child(tokens_text(id, n, cx)))
                    .into_any_element()
            })
            .collect();

        // Détail.
        let store = self.store.clone();
        let table_choice = choice(
            tr("Table", "Tableau"),
            "usage-breakdown",
            &breakdown,
            vec![(UsageBreakdown::Model, tr("By model", "Par modèle").into()), (UsageBreakdown::Time, unit.into())],
            move |b, _, cx| store.update(cx, |s, cx| s.set_usage_prefs(|p| p.breakdown = b, cx)),
            cx,
        );
        let table = if breakdown == UsageBreakdown::Model {
            let rows = models
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    vec![
                        div()
                            .when(m.model.is_none(), |d| d.text_color(t.fg_muted).italic())
                            .when(m.model.is_some(), |d| d.text_color(t.fg))
                            .child(model_label(m.model.as_deref()))
                            .into_any_element(),
                        div().text_color(t.fg_muted).child(provider_label(m.provider.as_deref(), engines)).into_any_element(),
                        tokens_text(&format!("m-{i}"), m.totals.tokens, cx),
                        cost_cell(&format!("m-{i}"), &m.totals, cx),
                        div().text_color(t.fg_muted).child(share_text(&m.totals, m.share, metric)).into_any_element(),
                    ]
                })
                .collect();
            table(&[tr("Model", "Modèle"), tr("Provider", "Fournisseur"), "Tokens", tr("Cost", "Coût"), tr("Share", "Part")], rows, cx)
        } else {
            let rows = by_time(&series)
                .iter()
                .map(|p| {
                    vec![
                        div().text_color(t.fg).child(point_label(p.start_ms, resolution, now, &zone)).into_any_element(),
                        tokens_text(&format!("t-{}", p.start_ms), p.totals.tokens, cx),
                        cost_cell(&format!("t-{}", p.start_ms), &p.totals, cx),
                    ]
                })
                .collect();
            table(&[if resolution == UsageResolution::Hour { tr("Hour", "Heure") } else { tr("Day", "Jour") }, "Tokens", tr("Cost", "Coût")], rows, cx)
        };

        vec![
            section("agents-usage-total", "Total", Some(div().child(period_text(period)).into_any_element()), false, total_card, cx).into_any_element(),
            section("agents-usage-providers", tr("Providers", "Fournisseurs"), None, false, group(provider_rows, cx), cx).into_any_element(),
            section(
                "agents-usage-time",
                tr("Over time", "Dans le temps"),
                Some(div().child(if resolution == UsageResolution::Hour { tr("local hours", "heures locales") } else { tr("local days", "jours locaux") }).into_any_element()),
                false,
                bars,
                cx,
            )
            .into_any_element(),
            section("agents-usage-types", tr("Token types", "Types de tokens"), None, false, group(type_rows, cx), cx).into_any_element(),
            section("agents-usage-table", tr("Details", "Détail"), Some(table_choice), false, table, cx).into_any_element(),
        ]
    }
}

/// L'info-bulle d'une barre « Dans le temps » : chaque fournisseur qui a consommé sur ce point
/// (« ≈ » pour un coût réparti au prorata, « Sans prix » sinon), le total s'ils sont plusieurs,
/// puis la part du point dans la période.
pub fn time_tip(title: String, rows: &[(Option<String>, String, UsageTotals)], total: &UsageTotals, period_sum: f64, metric: UsageMetric) -> ChartTip {
    let value = |t: &UsageTotals| format_metric(t, metric);
    let rows: Vec<TipRow> = rows
        .iter()
        .filter(|(_, _, t)| t.tokens > 0)
        .map(|(provider, name, t)| TipRow { provider: provider.clone(), name: name.clone(), value: value(t) })
        .collect();
    let part = metric_value(total, metric);
    let note = if total.tokens == 0 {
        Some(tr("No activity", "Aucune activité").to_string())
    } else if period_sum > 0.0 && part > 0.0 {
        let percent = part / period_sum * 100.0;
        Some(if percent < 1.0 { tr("Less than 1% of the period", "Moins de 1 % de la période").to_string() } else { tr_format!("{}% of the period", "{} % de la période", percent.round() as i64) })
    } else {
        None
    };
    ChartTip { title, total: (rows.len() > 1).then(|| value(total)), rows, note }
}

/// Première lecture de « Coût et tokens » : les sections des chiffres avec des squelettes à
/// leurs mesures (le total, une ligne de fournisseur, les barres, les quatre types, le détail).
fn figures_skeleton(period: UsagePeriod, cx: &App) -> Vec<AnyElement> {
    let t = *cx.tokens();
    let line = |id: &str, w: gpui_kit::DefiniteLength, h: f32| {
        div().h(px(h)).flex().items_center().child(skeleton(SharedString::from(format!("usage-sk-{id}")), div().h(px((h - 8.0).max(8.0))).w(w), cx))
    };
    let card = |body: gpui_kit::Div| div().rounded(px(12.0)).bg(t.group).px(px(14.0)).py(px(12.0)).child(body);
    let total = card(div().child(line("total", px(120.0).into(), 28.0)).child(line("total-sub", px(160.0).into(), 20.0)));
    // Une ligne de texte de la taille héritée : une espace insécable lui donne sa hauteur, le
    // squelette la couvre.
    let text_line = |id: &str, w: gpui_kit::DefiniteLength| {
        div().relative().w(w).child("\u{a0}").child(skeleton(
            SharedString::from(format!("usage-sk-{id}")),
            div().absolute().top(px(3.0)).bottom(px(3.0)).left_0().right_0(),
            cx,
        ))
    };
    // Mêmes boîtes que la ligne d'un fournisseur de `figures` : nom et montant, barre de part et
    // pourcentage, nombre de tâches.
    let providers = group(
        [row()
            .child(div().flex().flex_none().size(px(22.0)).items_center().justify_center().child(skeleton(
                "usage-sk-prov-icon",
                div().size(px(15.0)).rounded_full(),
                cx,
            )))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(div().flex().items_baseline().justify_between().gap(px(12.0)).child(text_line("prov-name", px(96.0).into())).child(text_line("prov-amount", px(64.0).into())))
                    .child(
                        div()
                            .mt(px(6.0))
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(skeleton("usage-sk-prov-bar", div().h(px(6.0)).min_w_0().flex_1().rounded_full(), cx))
                            .child(div().w(px(38.0)).flex_none().text_role(typography::CAPTION, cx).child(text_line("prov-share", px(30.0).into()))),
                    )
                    .child(div().mt(px(2.0)).text_role(typography::CAPTION, cx).child(text_line("prov-tasks", px(56.0).into()))),
            )
            .into_any_element()],
        cx,
    );
    let bars = div()
        .rounded(px(12.0))
        .bg(t.group)
        .px(px(14.0))
        .pt(px(12.0))
        .pb(px(8.0))
        .child(skeleton("usage-sk-bars", div().h(px(96.0)).w_full(), cx))
        .child(div().mt(px(6.0)).child(line("bars-axis", relative(1.0), 16.0)));
    let types = group(
        ["input", "cache-read", "cache-write", "output"].map(|k| row().min_h(px(40.0)).child(line(&format!("type-{k}"), relative(1.0), 20.0).flex_1()).into_any_element()),
        cx,
    );
    let table = card(div().flex().flex_col().gap(px(8.0)).children((0..3).map(|i| line(&format!("row-{i}"), relative(1.0), 20.0))));
    // Le nom accessible dit la lecture en cours : ni zéro ni « Aucune activité » avant la réponse.
    let total = div().id("usage-history-reading").role(Role::Status).aria_label(tr("Loading cost and tokens…", "Lecture du coût et des tokens…")).child(total);
    vec![
        section("agents-usage-total", "Total", Some(div().child(period_text(period)).into_any_element()), false, total, cx).into_any_element(),
        section("agents-usage-providers", tr("Providers", "Fournisseurs"), None, false, providers, cx).into_any_element(),
        section("agents-usage-time", tr("Over time", "Dans le temps"), None, false, bars, cx).into_any_element(),
        section("agents-usage-types", tr("Token types", "Types de tokens"), None, false, types, cx).into_any_element(),
        section("agents-usage-table", tr("Details", "Détail"), None, false, table, cx).into_any_element(),
    ]
}

/// La carte d'un compte : logo, nom, forfait, fenêtres, heure de lecture, refus.
fn account_card(meter: &Meter, engine: &EngineDescriptor, slot: &UsageSlot, now: i64, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let Some(view) = &slot.view else { return div().into_any_element() };
    let read = if view.live { slot.at } else { view.observed_at_ms };
    let plan = view.plan.as_deref().map(|plan| inser_agents::usage::plan_label(plan).to_owned());
    let label = meter_label(meter, Some(engine), Some(view));
    div()
        .id(ElementId::Name(format!("agents-usage-account-{}", meter.key).into()))
        .min_w(px(256.0))
        .flex_1()
        .rounded(px(12.0))
        .bg(t.group)
        .px(px(14.0))
        .py(px(12.0))
        .text_role(typography::LABEL, cx)
        .text_color(t.fg_soft)
        .child(
            div()
                .mb(px(8.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(provider_icon(&engine.id, 15.0, t.fg, cx))
                .child(
                    // Ids locaux (« title », « plan », « error ») : uniques sous celui de la carte.
                    div()
                        .id("title")
                        .role(gpui_kit::Role::Heading)
                        .aria_label(label.clone())
                        .tooltip(move |w, cx| tooltip(label.clone(), w, cx))
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_role(typography::ROW_TITLE.weight(FontWeight::SEMIBOLD), cx)
                        .text_color(t.fg)
                        .child(meter_name(meter, Some(engine), Some(view))),
                )
                // Un forfait que le fournisseur ne nomme pas (Grok) : rien à sa place.
                .when_some(plan, |d, plan| {
                    let tip = plan.clone();
                    d.child(div().id("plan").truncate().text_color(t.fg_muted).tooltip(move |w, cx| tooltip(tip.clone(), w, cx)).child(plan))
                }),
        )
        .children(usage_windows(&view.windows, now, cx))
        .when(view.windows.is_empty(), |d| d.child(div().text_color(t.fg_muted).child(unknown_reason(view))))
        .child(div().mt(px(8.0)).text_role(typography::CAPTION.tabular(), cx).text_color(t.fg_faint).child(match read {
            None => tr("Last check time unknown", "Heure de lecture inconnue").to_string(),
            Some(at) if view.live => tr_format!("Checked at {}", "Lu à {}", clock_label(at, now)),
            Some(at) => tr_format!("Latest log entry: {}", "Dernier relevé du journal : {}", clock_label(at, now)),
        }))
        .when_some(slot.error.clone(), |d, e| {
            d.child(
                div()
                    .id("error")
                    .role(gpui_kit::Role::Label)
                    .aria_label(tr_format!("Last check: {e}", "Dernière lecture : {e}"))
                    .mt(px(4.0))
                    .text_role(typography::CAPTION, cx)
                    .text_color(t.diag_error)
                    .child(tr_format!("Last check: {e}", "Dernière lecture : {e}")),
            )
        })
        .into_any_element()
}

/// La provenance des chiffres (AC-1.7), et la date de la table de prix une fois lue.
fn provenance(prices_as_of: Option<&str>, local: bool) -> String {
    let mut line = String::from(if local {
        tr(
            "Kernel, Bash and standalone CLI sessions. API estimates exclude your subscription.",
            "Sessions Kernel, Bash et CLI locales. Les estimations au tarif API excluent ton abonnement.",
        )
    } else {
        tr(
            "Kernel and Bash sessions. API estimates exclude your subscription.",
            "Sessions Kernel et Bash. Les estimations au tarif API excluent ton abonnement.",
        )
    });
    let kernel = prices_as_of.and_then(price_date).unwrap_or_else(|| tr("date unknown", "date inconnue"));
    line.push_str(&tr_format!(
        " Kernel includes deleted tasks and uses recorded costs when available (current rates, {kernel}).",
        " Le Kernel inclut les tâches supprimées et reprend les coûts enregistrés quand ils existent (tarifs actuels, {kernel})."
    ));
    if let Some(date) = inser_core::local_activity::prices_as_of() {
        line.push_str(&tr_format!(
            " Codex estimates use rates dated {date} with Standard as the reference for missing service tiers.",
            " Les estimations Codex utilisent les tarifs du {date} et la référence Standard si le niveau de service manque."
        ));
    }
    line
}

/// Choix exclusif compact (même dessin que `segmented`), nommé par `label`.
fn choice<T: Clone + PartialEq + 'static>(
    label: &'static str,
    id: &'static str,
    value: &T,
    options: Vec<(T, SharedString)>,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(div().text_role(typography::DESCRIPTION, cx).text_color(cx.tokens().fg_muted).child(label))
        .child(segmented(id, value, options, on_change, cx))
        .into_any_element()
}

/// Le résumé des barres dans le temps : « 24 heures, maximum 1,2 M (14 h) », ou rien sur la période.
pub fn bars_summary(points: usize, hours: bool, peak: Option<(String, String)>) -> String {
    match peak {
        Some((value, at)) => tr_format!("{points} {}, peak {value} ({at})", "{points} {}, maximum {value} ({at})", if hours { tr("hours", "heures") } else { tr("days", "jours") }),
        None => tr("No data for this period", "Aucune valeur sur la période").to_string(),
    }
}

/// Barre de part (0 à 1), sans couleur d'accent ; la valeur est dite à côté.
fn share_bar(share: f64, cx: &App) -> AnyElement {
    let t = cx.tokens();
    div()
        .h(px(6.0))
        .min_w_0()
        .flex_1()
        .overflow_hidden()
        .rounded_full()
        .bg(t.hairline)
        .child(div().h_full().rounded_full().bg(t.fg_muted).w(relative(share.clamp(0.0, 1.0) as f32)))
        .into_any_element()
}

/// Un nombre de tokens abrégé, l'exact en info-bulle.
fn tokens_text(id: &str, n: u64, cx: &App) -> AnyElement {
    let _ = cx;
    let tip = plural(n, "token");
    div()
        .id(ElementId::Name(format!("tok-{id}").into()))
        .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
        .child(format_tokens(n as f64))
        .into_any_element()
}

fn share_text(totals: &UsageTotals, share: f64, metric: UsageMetric) -> String {
    if metric == UsageMetric::Cost && totals.known_usd.is_none() {
        return "—".into();
    }
    tr_format!("{}%", "{} %", (share * 100.0).round() as i64)
}

/// La valeur d'une mesure, « ≈ » quand une part du coût est répartie au prorata.
fn amount(id: &str, totals: &UsageTotals, metric: UsageMetric, cx: &App) -> AnyElement {
    if metric == UsageMetric::Cost && totals.known_usd.is_none() {
        return tag(tr("Unpriced", "Sans prix"), cx).into_any_element();
    }
    let tip: Option<String> = match metric {
        UsageMetric::Cost if totals.proportional => Some(prorata().into()),
        UsageMetric::Tokens => Some(plural(totals.tokens, "token")),
        _ => None,
    };
    div()
        .id(ElementId::Name(format!("amount-{id}").into()))
        .when_some(tip, |d, tip| d.tooltip(move |w, cx| tooltip(tip.clone(), w, cx)))
        .child(format_metric(totals, metric))
        .into_any_element()
}

/// Le coût d'une ligne : « Sans prix », « ≈ » au prorata, et les tokens sans prix à côté.
fn cost_cell(id: &str, totals: &UsageTotals, cx: &App) -> AnyElement {
    let t = cx.tokens();
    if totals.known_usd.is_none() {
        return tag(tr("Unpriced", "Sans prix"), cx).into_any_element();
    }
    div()
        .flex()
        .items_baseline()
        .justify_end()
        .gap(px(6.0))
        .child(
            div()
                .id(ElementId::Name(format!("cost-{id}").into()))
                .when(totals.proportional, |d| d.tooltip(|w, cx| tooltip(prorata(), w, cx)))
                // Un seul texte : deux enfants texte s'empileraient (« ≈ » au-dessus du montant).
                .child(format_metric(totals, UsageMetric::Cost)),
        )
        .when(totals.unpriced_tokens > 0, |d| {
            d.child(
                div()
                    .id(ElementId::Name(format!("cost-{id}-unpriced").into()))
                    .role(gpui_kit::Role::Label)
                    .aria_label(unpriced_note(totals.unpriced_tokens))
                    .text_role(typography::CAPTION, cx)
                    .text_color(t.diag_warning)
                    .child(unpriced_note(totals.unpriced_tokens)),
            )
        })
        .into_any_element()
}

/// Tableau sur `group` : en-têtes `fg-muted`, première colonne à gauche, les autres à droite.
fn table(head: &[&str], rows: Vec<Vec<AnyElement>>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let col = |i: usize| if i == 0 { div().flex_1().min_w_0().max_w(px(260.0)).truncate() } else { div().w(px(112.0)).flex_none().flex().justify_end().whitespace_nowrap() };
    div()
        .overflow_hidden()
        .rounded(px(12.0))
        .bg(t.group)
        .text_role(typography::LABEL.tabular(), cx)
        .child(
            div()
                .flex()
                .gap(px(8.0))
                .border_b_1()
                .border_color(t.group_line)
                .px(px(14.0))
                .py(px(8.0))
                .text_role(typography::SECTION_HEADER, cx)
                .text_color(t.fg_muted)
                .children(head.iter().enumerate().map(|(i, h)| col(i).child(h.to_string()))),
        )
        .children(rows.into_iter().enumerate().map(|(r, cells)| {
            div()
                .flex()
                .gap(px(8.0))
                .when(r > 0, |d| d.border_t_1().border_color(t.group_line))
                .px(px(14.0))
                .py(px(8.0))
                .children(cells.into_iter().enumerate().map(|(i, c)| col(i).child(c)))
        }))
        .into_any_element()
}

impl Render for UsagePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let ready = s.link == HarnessLink::Ready;
        let lost = match &s.link {
            HarnessLink::Lost { reason, .. } => Some(reason.clone()),
            _ => None,
        };
        let engines = s.settings_engines().to_vec();
        let meters = meters_of(&engines, &s.meter_accounts);
        let connected = shown_tabs(&meters, &s.usage);
        let tabs = provider_tabs(&connected, &engines);
        let active = active_tab(&tabs, &s.usage_prefs.tab).cloned();
        let reading = meters.iter().any(|m| s.usage.get(&m.key).and_then(|u| u.at).is_none());
        let read_at = connected.iter().filter_map(|m| s.usage.get(&m.key).and_then(|u| u.at)).max().unwrap_or(0);
        // Première lecture : la section et ses squelettes, si le harness offre la méthode (sinon
        // elle n'apparaîtrait que pour disparaître à la réponse « méthode inconnue »).
        let history_visible = !s.usage_history.unsupported
            && (s.usage_history.summary.is_some() || s.usage_history.error.is_some() || s.harness_offers("harness_usage_summary"));
        // Le fournisseur de l'onglet : il restreint l'activité et le coût, nommé à droite des deux.
        let only = active.as_ref().map(|t| t.provider.clone());
        let only_name = only.as_deref().map(|p| provider_label(Some(p), &engines));
        let only_label = only_name.as_ref().map(|n| tr_format!("provider {n}", "fournisseur {n}"));
        let busy = self.busy(&meters, cx);
        let now = inser_agents::now_ms();

        let help = usage_help(ready, reading, connected.len(), read_at, now);
        let mut page = div().child(page_head(tr("Plan & usage", "Forfait et usage"), help, None, cx));

        let refresh_icon = Icon::new(Lucide::RefreshCw).with_size(px(13.0));
        let refresh: AnyElement = if busy {
            inser_ui::primitives::spin(refresh_icon, std::time::Duration::from_millis(1000)).into_any_element()
        } else {
            refresh_icon.into_any_element()
        };
        let active_key = active.as_ref().map_or("all".to_string(), |t| t.key().to_string());
        let bar = div()
            .mb(px(24.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .when(ready, |d| d.child(self.account_tabs(&tabs, &active_key, &engines, cx)))
            .when(ready, |d| {
                d.child(
                    div().flex_none().when(busy, |d| d.opacity(0.6)).child(
                        Button::new("usage-refresh")
                            .tone(Tone::Ghost)
                            .child(refresh)
                            .child(if busy { tr("Refreshing…", "Actualisation…") } else { tr("Refresh", "Actualiser") })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !busy {
                                    this.refresh(cx);
                                }
                            })),
                    ),
                )
            });
        page = page.child(bar);

        if !ready {
            let body = match lost {
                Some(reason) => row()
                    .child(div().flex_none().text_color(t.diag_error).child(Icon::new(Lucide::CircleAlert).with_size(px(15.0))))
                    .child(
                        div()
                            .id("usage-lost")
                            .role(gpui_kit::Role::Label)
                            .aria_label(tr_format!(
                                "Harness stopped or unavailable: {reason}. Usage will load when it responds.",
                                "Harness arrêté ou absent : {reason}. L'usage se lit quand il répond."))
                            .min_w_0()
                            .flex_1()
                            .text_color(t.fg_soft)
                            .child(tr_format!(
                                "Harness stopped or unavailable: {reason}. Usage will load when it responds.",
                                "Harness arrêté ou absent : {reason}. L'usage se lit quand il répond.")),
                    )
                    .into_any_element(),
                None => pending(tr("Connecting to the harness…", "Connexion au harness…"), cx),
            };
            return page.child(group([body], cx));
        }

        let shown: Vec<Meter> = match &active {
            Some(t) => t.meters.clone(),
            None => connected,
        };
        let plans = self.plans(&meters, &shown, &engines, cx);
        page = page
            .child(section("agents-usage-plans", if active.is_some() && shown.len() == 1 { tr("Plan", "Forfait") } else { tr("Plans", "Forfaits") }, None, true, plans, cx))
            .child(section(
                "agents-usage-activity",
                tr("Activity", "Activité"),
                only_label.map(|l| div().child(l).into_any_element()),
                false,
                self.panel.clone(),
                cx,
            ));
        if history_visible {
            page = page.children(self.history(&engines, only.as_deref(), only_name.as_deref(), cx));
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::UsageBucket;

    fn summary(buckets: Vec<UsageBucket>) -> UsageSummary {
        UsageSummary { since_ms: 0, until_ms: 1, read_at_ms: 1, prices_as_of: "2026-11-01".into(), buckets, providers: vec![] }
    }

    #[test]
    fn aide_de_la_page() {
        use inser_core::i18n::{Language, with_language};
        assert_eq!(usage_help(false, true, 0, 0, 0), "Plans, quota windows and account activity.");
        assert_eq!(usage_help(true, true, 0, 0, 0), "Loading accounts…");
        assert_eq!(usage_help(true, false, 0, 0, 0), "0 subscription accounts connected");
        assert_eq!(usage_help(true, false, 1, 0, 0), "1 subscription account connected");
        let help = usage_help(true, false, 2, 1_800_000_000_000, 1_800_000_060_000);
        assert!(help.starts_with("2 subscription accounts connected · checked at "), "{help}");
        with_language(Language::French, || {
            assert_eq!(usage_help(true, false, 0, 0, 0), "0 compte d'abonnement connecté");
            let help = usage_help(true, false, 2, 1_800_000_000_000, 1_800_000_060_000);
            assert!(help.starts_with("2 comptes d'abonnement connectés · lus à "), "{help}");
        });
    }

    #[test]
    fn sections_selon_le_harness() {
        // Hors ligne : rien que l'état du lien.
        assert!(section_titles(false, false, None, false, false).is_empty());
        // Harness 0.2.4 sans harness_usage_summary : forfaits et activité seulement.
        assert_eq!(section_titles(true, false, None, false, true), ["Plans", "Activity"]);
        // Un onglet de compte : « Forfait ».
        assert_eq!(section_titles(true, true, None, false, false), ["Plan", "Activity"]);
        // Détail vide : la section seule.
        let empty = summary(vec![]);
        assert_eq!(section_titles(true, false, Some(&empty), false, false), ["Plans", "Activity", "Cost and tokens"]);
        // Refus : la section dit le refus.
        assert_eq!(section_titles(true, false, None, true, false), ["Plans", "Activity", "Cost and tokens"]);
    }

    #[test]
    fn resume_des_barres() {
        assert_eq!(bars_summary(24, true, Some(("1.2M".into(), "14:00".into()))), "24 hours, peak 1.2M (14:00)");
        assert_eq!(bars_summary(7, false, None), "No data for this period");
    }

    #[test]
    fn un_onglet_par_fournisseur() {
        use crate::test_support::engine;
        use inser_agents::harness::{EngineAccount, ListedAccount};
        use inser_agents::usage::UsageTarget;
        let meter = |engine: &str, provider: &str, id: &str| Meter {
            key: format!("{provider}|a:{id}"),
            engine: engine.into(),
            account: ListedAccount {
                account: EngineAccount { id: id.into(), label: None, created_at_ms: None, error: None, borrowed: id == "cli" },
                duplicate_of: None,
            },
            alone: false,
            target: UsageTarget { provider: provider.into(), account: Some(id.into()), instance: None },
        };
        let mut engines = vec![engine("codex", "Codex", "ChatGPT"), engine("claude", "Claude Code", "Claude"), engine("grok", "Grok", "Grok")];
        engines[0].provider = "chatgpt".into();
        let shown =
            [meter("codex", "chatgpt", "cli"), meter("claude", "claude", "cli"), meter("grok", "grok", "cli"), meter("claude", "claude", "perso")];
        let tabs = provider_tabs(&shown, &engines);
        let names: Vec<_> = tabs.iter().map(|t| (t.provider.as_str(), t.meters.len())).collect();
        assert_eq!(names, [("chatgpt", 1), ("claude", 2), ("grok", 1)]);
        // Un compte précis (carte du pied, ancien choix retenu) ouvre l'onglet de son fournisseur.
        assert_eq!(active_tab(&tabs, "claude|a:perso").map(ProviderTab::key), Some("claude|a:cli"));
        assert_eq!(active_tab(&tabs, "all"), None);
        assert_eq!(active_tab(&tabs, "claude|a:parti"), None);
        assert!(provider_tabs(&[], &engines).is_empty());
    }

    #[test]
    fn onglets_au_clavier() {
        assert_eq!(tab_key("right", 0, 3), Some(1));
        assert_eq!(tab_key("right", 2, 3), Some(0));
        assert_eq!(tab_key("left", 0, 3), Some(2));
        assert_eq!(tab_key("home", 2, 3), Some(0));
        assert_eq!(tab_key("end", 0, 3), Some(2));
        assert_eq!(tab_key("a", 0, 3), None);
    }

    #[test]
    fn info_bulle_dans_le_temps() {
        use inser_core::i18n::{Language, with_language};
        let totals = |tokens: u64, usd: f64, unpriced: u64, proportional: bool| UsageTotals {
            tokens,
            known_usd: (tokens > unpriced).then_some(usd),
            unpriced_tokens: unpriced,
            proportional,
            ..inser_agents::usage_summary::empty_totals()
        };
        let rows = vec![
            (Some("claude".to_string()), "Claude".to_string(), totals(1000, 1.5, 0, true)),
            (Some("chatgpt".to_string()), "ChatGPT".to_string(), totals(0, 0.0, 0, false)),
            (None, "Unknown provider".to_string(), totals(200, 0.0, 200, false)),
        ];
        let all = totals(1200, 1.5, 200, true);
        let tip = time_tip("14:00".into(), &rows, &all, 6.0, UsageMetric::Cost);
        assert_eq!(tip.title, "14:00");
        // Les fournisseurs sans consommation sur ce point n'ont pas de ligne.
        let rows_text: Vec<(Option<&str>, &str)> = tip.rows.iter().map(|r| (r.provider.as_deref(), r.value.as_str())).collect();
        assert_eq!(rows_text, [(Some("claude"), "≈ $1.50"), (None, "Unpriced")]);
        assert_eq!(tip.total.as_deref(), Some("≈ $1.50"));
        assert_eq!(tip.note.as_deref(), Some("25% of the period"));
        with_language(Language::French, || {
            let tip = time_tip("14 h".into(), &rows, &all, 6.0, UsageMetric::Cost);
            assert_eq!(tip.rows[1].value, "Sans prix");
            assert_eq!(tip.total.as_deref(), Some("≈ 1,50 $"));
            assert_eq!(tip.note.as_deref(), Some("25 % de la période"));
        });
        // Un point vide le dit.
        let empty = time_tip("15:00".into(), &[], &inser_agents::usage_summary::empty_totals(), 6.0, UsageMetric::Tokens);
        assert_eq!((empty.rows.len(), empty.total, empty.note.as_deref()), (0, None, Some("No activity")));
    }

    #[test]
    fn provenance_et_table_de_prix() {
        let unknown = provenance(None, false);
        assert!(unknown.contains("date unknown") && !unknown.contains("standalone CLI"));
        let known = provenance(Some("2026-11-01"), true);
        assert!(known.contains("standalone CLI") && known.contains("2026-11-01"));
        assert!(known.contains("exclude your subscription") && known.contains("Standard"));
        assert!(!provenance(Some("2026-02-31"), false).contains("2026-02-31"));
    }
}
