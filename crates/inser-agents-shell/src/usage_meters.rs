//! Compteurs d'usage du pied de la barre latérale, à gauche de la roue des réglages
//! (AC-1.3) : une pastille par fournisseur dont un compte d'abonnement est connecté, un anneau
//! autour de la marque du moteur et le pourcentage de la fenêtre la plus consommée (logique dans
//! `inser_agents::usage`). Un fournisseur à plusieurs comptes ([`group_meters`]) en porte le
//! nombre en badge ([`badge_text`]) ; son anneau montre le compte le plus contraint
//! ([`lead_index`]) et son nom accessible a une ligne par compte ([`group_summary`]).
//! Au survol, la carte : forfait, chaque fenêtre et sa réinitialisation de chaque compte, puis les
//! tokens du jour du fournisseur. Au clic, la page « Forfait et usage » des réglages sur l'onglet du
//! compte de l'anneau ; dans la carte d'un fournisseur à plusieurs comptes, le nom de chacun ouvre
//! son onglet. Rien d'inventé : « — » et sa raison quand l'usage n'est pas connu. Harness absent,
//! arrêté ou Bash : aucun compteur. Barre latérale trop étroite pour les compteurs et leur
//! pourcentage sur une ligne : les anneaux seuls ([`labels_shown`]), le pourcentage restant dans
//! le nom accessible et la carte.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::hover_card::HoverCard;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, Context, ElementId, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, TextRun, Window, div, px,
};
use inser_agents::harness::{AccountView, EngineDescriptor, ListedAccount, UsageWindow};
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::settings::setup::account_name;
use inser_agents::settings::usage_activity_store::{JournalActivity, UsageActivityStore};
use inser_agents::store::{AgentsStore, HarnessLink};
use inser_agents::usage::{
    Meter, USAGE_TIMING, UsageSlot, UsageTarget, busiest, clock_label, meter_shown, meters_of, percent, unknown_reason, usage_level,
    window_label, short_window_label,
};
use inser_agents::usage_activity::{compact, local_day};
use inser_agents::zone::LocalZone;
use inser_agents_ui::widgets::provider_icon::provider_icon;
use inser_agents_ui::widgets::status::{NOW_EVERY, tick_every};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::{floating, progress_ring, pulse, skeleton};
use inser_ui::typography::{self, TextRole, Typography as _};

use crate::usage_windows::{level_color, usage_row, window_spoken};

/// Largeur de la carte (px).
const CARD_WIDTH: f32 = 224.0;
const CARD_RADIUS: f32 = 10.0;
/// La marge de la carte autour de ses lignes, puis celle du texte dans une ligne. Le fond de survol
/// tient entre les deux : une marge négative le ferait rogner par la liste qui défile, coins compris.
const CARD_PAD: f32 = 4.0;
const CARD_INSET: f32 = 7.0;
/// Survol avant l'ouverture, et sursis pour passer de la pastille à la carte.
const OPEN_DELAY: Duration = Duration::from_millis(150);
const CLOSE_DELAY: Duration = Duration::from_millis(150);
/// Au-delà, un relevé dit son âge.
const STALE_AFTER: i64 = 30 * 60_000;

/// Une pastille (px) : marge gauche, anneau, interstice avant le pourcentage, marge droite ;
/// interstice entre deux pastilles. Sans pourcentage, la marge droite vaut la gauche (pastille
/// de 30 px).
const PILL_PAD: f32 = 4.0;
const RING: f32 = 22.0;
const LABEL_GAP: f32 = 6.0;
const LABEL_PAD: f32 = 8.0;
const PILL_GAP: f32 = 2.0;
/// Le pourcentage : le texte du pied de la barre latérale (14 / 500), en chiffres tabulaires.
/// Rendu et mesure (`labels_shown`) passent tous deux par ce rôle.
const LABEL: TextRole = typography::SIDEBAR_NAV.tabular();

/// Largeur d'une pastille dont le pourcentage mesure `label` px (`None` : l'anneau seul).
pub fn pill_width(label: Option<f32>) -> f32 {
    match label {
        Some(w) => PILL_PAD + RING + LABEL_GAP + w + LABEL_PAD,
        None => 2.0 * PILL_PAD + RING,
    }
}

/// Largeur de `count` anneaux sans pourcentage.
pub fn rings_width(count: usize) -> f32 {
    count as f32 * pill_width(None) + PILL_GAP * count.saturating_sub(1) as f32
}

/// Les pourcentages s'affichent-ils ? Oui si toutes les pastilles, avec leur pourcentage
/// (`labels` : la largeur mesurée de chacun), tiennent sur une ligne dans `room` px ; sinon les
/// anneaux seuls, pour que le pied reste une rangée. Sans compteur : oui (rien à masquer).
pub fn labels_shown(room: f32, labels: &[f32]) -> bool {
    let row: f32 = labels.iter().map(|w| pill_width(Some(*w))).sum::<f32>()
        + PILL_GAP * labels.len().saturating_sub(1) as f32;
    row <= room
}

/// Le nom d'un compteur : le fournisseur, et le compte s'il y en a plusieurs.
pub fn meter_name(meter: &Meter, engine: &EngineDescriptor) -> String {
    if meter.alone {
        engine.provider_name.clone()
    } else {
        format!("{} · {}", engine.provider_name, account_name(&meter.account.account))
    }
}

/// L'info-bulle d'un compteur : la fenêtre la plus consommée, ou la raison de l'inconnu.
pub fn meter_summary(name: &str, view: &AccountView, now: i64) -> String {
    match busiest(&view.windows, now) {
        Some((w, used)) => tr_format!("{name} usage · {} over {}", "Usage de {name} : {}, fenêtre {}", percent(used), window_label(&w)),
        None => tr_format!("{name} usage unavailable · {}", "Usage de {name} inconnu : {}", unknown_reason(view)),
    }
}

/// Les tokens du jour d'un fournisseur au journal du harness ; `None` : rien à en dire.
pub fn today_tokens(journal: &JournalActivity, provider: &str, now: i64) -> Option<String> {
    let today = local_day(now, &LocalZone);
    let day = journal.read.data.as_ref()?.iter().filter(|p| p.provider == provider).flat_map(|p| &p.days).find(|d| d.day == today)?;
    match day.tokens {
        0 => None,
        1 => Some("1 token".into()),
        n => Some(format!("{} tokens", compact(n as f64))),
    }
}

/// Le badge du nombre de comptes (px) : pastille de 12 px posée sur le coin bas droit de
/// l'anneau, 4 px au-delà ; elle ne sort pas de la pastille du compteur. Placée là, elle ne
/// cache de l'arc que la part entre 30 et 45 % environ.
const BADGE: f32 = 12.0;
const BADGE_OUT: f32 = 4.0;
/// Le chiffre du badge : 10 / 12 px medium, chiffres tabulaires.
const BADGE_TEXT: TextRole = typography::MICRO.weight(FontWeight::MEDIUM).tabular();
/// La carte d'un fournisseur à plusieurs comptes défile au-delà de la hauteur de la fenêtre moins
/// cette marge (pied, « Aujourd'hui », marges de la carte).
const CARD_ROOM: f32 = 160.0;

/// Un compte affiché au pied : son compteur, son moteur, sa vue et l'échec de la dernière lecture.
#[derive(Clone)]
pub struct Shown {
    pub meter: Meter,
    pub engine: EngineDescriptor,
    pub view: AccountView,
    pub read_error: Option<String>,
}

/// Une pastille du pied : les comptes affichés d'un fournisseur, dans l'ordre de `meters_of`
/// (jamais vide), et celui que montrent l'anneau, le pourcentage et le clic.
#[derive(Clone)]
pub struct Group {
    pub provider: String,
    pub accounts: Vec<Shown>,
    /// Index dans `accounts` du compte le plus contraint ([`lead_index`]).
    pub lead: usize,
}

impl Group {
    /// Le compte de l'anneau.
    pub fn lead(&self) -> &Shown {
        &self.accounts[self.lead.min(self.accounts.len().saturating_sub(1))]
    }
}

/// Le compte le plus contraint : la plus grande part consommée (la fenêtre la plus consommée de
/// chacun) ; à égalité, le premier. Un compte sans relevé ne passe jamais devant un compte lu ;
/// aucun relevé : le premier.
pub fn lead_index<'a>(views: impl IntoIterator<Item = &'a AccountView>, now: i64) -> usize {
    let mut best: Option<(usize, f64)> = None;
    for (i, view) in views.into_iter().enumerate() {
        if let Some((_, used)) = busiest(&view.windows, now)
            && best.is_none_or(|(_, b)| used > b)
        {
            best = Some((i, used));
        }
    }
    best.map_or(0, |(i, _)| i)
}

/// Les comptes affichés, dans l'ordre de `meters_of` : lus, connectés, sur un forfait
/// ([`meter_shown`]). Un compte déconnecté ou pas encore lu n'a ni compteur ni place dans le badge.
pub fn shown_accounts(
    engines: &[EngineDescriptor],
    lists: &BTreeMap<String, Vec<ListedAccount>>,
    usage: &HashMap<String, UsageSlot>,
) -> Vec<Shown> {
    meters_of(engines, lists)
        .into_iter()
        .filter_map(|meter| {
            let engine = engines.iter().find(|e| e.id == meter.engine)?.clone();
            let slot = usage.get(&meter.key).filter(|slot| meter_shown(Some(slot)))?;
            let view = slot.view.clone()?;
            Some(Shown { meter, engine, view, read_error: slot.error.clone() })
        })
        .collect()
}

/// Les pastilles du pied : une par fournisseur, à la place de son premier compte. Un compte déjà
/// vu (même clé : deux moteurs d'un même fournisseur) ne compte qu'une fois.
pub fn group_meters(shown: Vec<Shown>, now: i64) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for s in shown {
        match groups.iter_mut().find(|g| g.provider == s.engine.provider) {
            Some(g) => {
                if !g.accounts.iter().any(|a| a.meter.key == s.meter.key) {
                    g.accounts.push(s);
                }
            }
            None => groups.push(Group { provider: s.engine.provider.clone(), accounts: vec![s], lead: 0 }),
        }
    }
    for g in &mut groups {
        g.lead = lead_index(g.accounts.iter().map(|a| &a.view), now);
    }
    groups
}

/// Le badge d'une pastille : le nombre de comptes à partir de deux, « 9+ » au-delà de neuf (le
/// nombre exact reste dans le nom accessible, une ligne par compte, et la carte).
pub fn badge_text(count: usize) -> Option<String> {
    match count {
        0 | 1 => None,
        2..=9 => Some(count.to_string()),
        _ => Some("9+".into()),
    }
}

/// Le nom accessible d'une pastille : l'info-bulle de chacun de ses comptes, une ligne par compte.
pub fn group_summary(group: &Group, now: i64) -> String {
    group.accounts.iter().map(|a| meter_summary(&meter_name(&a.meter, &a.engine), &a.view, now)).collect::<Vec<_>>().join("\n")
}

/// Le titre d'un compte dans la carte : le moteur, et le compte s'il y en a plusieurs.
/// La page « Forfait et usage » des réglages, sur l'onglet d'un compte.
fn open_usage_tab(store: &Entity<AgentsStore>, tab: String, cx: &mut App) {
    store.update(cx, |s, cx| {
        s.set_usage_prefs(|p| p.tab = tab, cx);
        s.open_settings(Some(SettingsPage::Named(NamedPage::Usage)), cx);
    });
}

/// Un compte dans la carte.
#[derive(Clone)]
struct CardAccount {
    /// L'onglet du compte (`Meter::key`).
    tab: String,
    name: SharedString,
    view: AccountView,
    read_error: Option<String>,
}

/// Ce que montre la carte d'une pastille : le fournisseur une fois, puis ses comptes.
#[derive(Clone)]
struct Card {
    provider: String,
    engine: String,
    title: SharedString,
    accounts: Vec<CardAccount>,
}

/// Ce que tous les comptes ont en commun se dit une fois, en tête ; `None` s'ils diffèrent.
fn shared<T: PartialEq>(values: impl IntoIterator<Item = T>) -> Option<T> {
    let mut values = values.into_iter();
    let first = values.next()?;
    values.all(|v| v == first).then_some(first)
}

/// Un compte de la carte : une ligne par fenêtre de quota, puis ce qui en trouble la lecture (relevé
/// ancien, erreurs). Parmi plusieurs comptes, un bouton qui ouvre son onglet ; avec une seule
/// fenêtre, sa ligne porte directement son nom.
fn account_section(a: &CardAccount, i: usize, card: &Card, now: i64, store: &Entity<AgentsStore>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let several = card.accounts.len() > 1;
    let view = &a.view;
    let known = busiest(&view.windows, now).is_some();
    let same_plan = shared(card.accounts.iter().map(|a| a.view.plan.clone())).is_some();
    let same_window = shared(card.accounts.iter().map(|a| a.view.windows.iter().map(short_window_label).collect::<Vec<_>>())).is_some();
    let note = |text: String| div().text_role(typography::CAPTION, cx).text_color(t.fg_muted).child(text);
    let error = |id: &'static str, text: SharedString| {
        div().id(id).role(gpui_kit::Role::Label).aria_label(text.clone()).text_role(typography::CAPTION, cx).text_color(t.diag_error).child(text)
    };
    // Une fenêtre par compte : le nom du compte suffit, et celui de la fenêtre si elles diffèrent.
    let own_line = several && !(view.windows.len() == 1 && same_plan);
    let row_name = |w: &UsageWindow| -> SharedString {
        let window = short_window_label(w);
        if !several || own_line {
            window.into()
        } else if same_window {
            a.name.clone()
        } else {
            format!("{} · {window}", a.name).into()
        }
    };
    let spoken: Vec<String> = view.windows.iter().map(|w| window_spoken(&short_window_label(w), w, now)).collect();
    div()
        .id(("usage-detail-account", i))
        .test_support()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .px(px(CARD_INSET))
        .when(own_line, |d| {
            d.child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(8.0))
                    .child(div().min_w_0().flex_1().truncate().text_color(t.fg).child(a.name.clone()))
                    .when_some(view.plan.clone().filter(|_| !same_plan), |d, plan| {
                        d.child(div().flex_none().text_role(typography::CAPTION, cx).text_color(t.fg_faint).child(plan))
                    }),
            )
        })
        .children(view.windows.iter().enumerate().map(|(n, w)| {
            let row = usage_row(row_name(w), w, now, cx).id(("usage-window", n)).test_support();
            // Dans un bouton, les fenêtres sont dites par sa description.
            if several { row } else { row.role(gpui_kit::Role::Label).aria_label(spoken[n].clone()) }
        }))
        .when(!known, |d| d.child(div().text_color(t.fg_muted).child(unknown_reason(view))))
        .when_some(view.observed_at_ms.filter(|at| !view.live || now - at > STALE_AFTER), |d, at| {
            d.child(note(tr_format!("Last reading · {}", "Dernier relevé : {}", clock_label(at, now))))
        })
        .when_some(view.error.clone().filter(|_| known), |d, e| d.child(error("usage-detail-error", e.into())))
        .when_some(a.read_error.clone(), |d, e| {
            d.child(error("usage-detail-read-error", tr_format!("Last refresh · {e}", "Dernière lecture : {e}").into()))
        })
        .when(several, |d| {
            let (store, tab) = (store.clone(), a.tab.clone());
            let opens = tr("Opens Plan & usage on this account", "Ouvre Forfait et usage sur ce compte");
            d.role(gpui_kit::Role::Button)
                .aria_label(a.name.clone())
                .aria_description(spoken.iter().map(String::as_str).chain([opens]).collect::<Vec<_>>().join(" · "))
                .py(px(6.0))
                // Le rayon de la carte moins sa marge : les deux arrondis se suivent.
                .rounded(px(CARD_RADIUS - CARD_PAD))
                .cursor_pointer()
                .hover(move |s| s.bg(t.chrome_hover))
                .on_click(move |_, _, cx| open_usage_tab(&store, tab.clone(), cx))
        })
        .into_any_element()
}

fn card(card: &Card, activity: &Entity<UsageActivityStore>, store: &Entity<AgentsStore>, window: &Window, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let now = inser_agents::now_ms();
    let several = card.accounts.len() > 1;
    let plan = shared(card.accounts.iter().map(|a| a.view.plan.clone())).flatten();
    // Une seule fenêtre, la même partout : elle se dit une fois, à côté du forfait.
    let common = several
        .then(|| shared(card.accounts.iter().map(|a| a.view.windows.iter().map(short_window_label).collect::<Vec<_>>())))
        .flatten()
        .filter(|windows| windows.len() == 1)
        .and_then(|windows| windows.into_iter().next());
    let aside = plan.into_iter().chain(common).collect::<Vec<_>>().join(" · ");
    let today = today_tokens(&activity.read(cx).journal, &card.provider, now);
    let room = (f32::from(window.viewport_size().height) - CARD_ROOM).max(120.0);
    floating(cx)
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(t.hairline)
        .w(px(CARD_WIDTH))
        .flex()
        .flex_col()
        .gap(px(if several { 2.0 } else { 9.0 }))
        .p(px(CARD_PAD))
        .py(px(if several { CARD_PAD } else { CARD_PAD + CARD_INSET }))
        .text_size(typography::scaled(typography::size::XS, cx))
        .line_height(typography::scaled(typography::leading::COMPACT_PX, cx))
        .text_color(t.fg)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(CARD_INSET))
                .when(several, |d| d.pt(px(CARD_INSET)))
                .child(provider_icon(&card.engine, 13.0, t.fg_soft, cx))
                .child(
                    div()
                        .id("usage-detail-title")
                        .role(gpui_kit::Role::Heading)
                        .aria_label(card.title.clone())
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .font_weight(typography::rendered_weight(inser_ui::appearance::FONT_SANS, FontWeight::MEDIUM))
                        .child(card.title.clone()),
                )
                .when(!aside.is_empty(), |d| d.child(div().flex_none().text_role(typography::CAPTION, cx).text_color(t.fg_faint).child(aside))),
        )
        .child(
            div()
                .id("usage-detail-accounts")
                .test_support()
                .flex()
                .flex_col()
                .gap(px(if several { 1.0 } else { 9.0 }))
                // Beaucoup de comptes : la liste défile sous l'en-tête.
                .when(several, |d| d.max_h(px(room)).overflow_y_scroll())
                .children(card.accounts.iter().enumerate().map(|(i, a)| account_section(a, i, card, now, store, cx))),
        )
        // Un jour sans rien n'a pas de ligne.
        .when_some(today, |d, today| {
            d.child(
                div()
                    .id("usage-detail-today")
                    .role(gpui_kit::Role::Label)
                    .aria_label(tr_format!("Today · {today}", "Aujourd'hui : {today}"))
                    .flex()
                    .justify_between()
                    .gap(px(8.0))
                    .px(px(CARD_INSET))
                    .when(several, |d| d.pt(px(2.0)).pb(px(CARD_INSET)))
                    .text_role(typography::CAPTION.tabular(), cx)
                    .text_color(t.fg_faint)
                    .child(tr("Today", "Aujourd'hui"))
                    .child(today),
            )
        })
        .into_any_element()
}

/// Le nombre de pastilles du dernier lancement, pour garder leur place pendant la lecture.
const COUNT_KEY: &str = "inser.agents.usage.meters";
/// Sans lancement précédent : Claude et ChatGPT. Au-delà de quatre, la rangée défile.
const DEFAULT_COUNT: usize = 2;
const MAX_COUNT: usize = 4;
/// Largeur du pourcentage attendu (« 81 % »).
const SKELETON_LABEL: f32 = 30.0;

/// Une pastille attendue, aux mesures de la vraie.
fn meter_skeleton(index: usize, label: bool, cx: &App) -> AnyElement {
    div()
        .id(SharedString::from(format!("usage-meter-loading-{index}")))
        .role(gpui_kit::Role::Label)
        .aria_label(tr("Reading usage…", "Lecture de l’usage…"))
        .flex()
        .flex_none()
        .h(px(32.0))
        .items_center()
        .gap(px(LABEL_GAP))
        .pl(px(PILL_PAD))
        .pr(px(if label { LABEL_PAD } else { PILL_PAD }))
        .child(pulse(("usage-meter-ring", index), div().size(px(RING)).flex_none().rounded_full().bg(cx.tokens().hairline)))
        .when(label, |d| d.child(skeleton(("usage-meter-label", index), div().h(px(10.0)).w(px(SKELETON_LABEL)), cx)))
        .test_support()
        .into_any_element()
}

/// Les compteurs du pied.
pub struct UsageMeters {
    store: Entity<AgentsStore>,
    activity: Entity<UsageActivityStore>,
    /// Le fournisseur dont la carte est ouverte.
    open: Option<String>,
    /// Pastilles attendues pendant la première lecture ([`COUNT_KEY`]).
    expected: usize,
    _poll: Task<()>,
    _tick: Task<()>,
    _observe: [Subscription; 2],
}

impl UsageMeters {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let activity = UsageActivityStore::global(cx);
        let expected = inser_agents::persist::storage(cx).get_json(COUNT_KEY).as_u64().map_or(DEFAULT_COUNT, |n| (n as usize).min(MAX_COUNT));
        let observe = [cx.observe(&store, |this, _, cx| {
            this.remember_count(cx);
            cx.notify();
        }), cx.observe(&activity, |_, _, cx| cx.notify())];
        // Les comptes et leur usage sont relus toutes les 10 minutes tant que le harness répond.
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(USAGE_TIMING.every as u64)).await;
                let Ok(task) = this.update(cx, |this, cx| {
                    let store = this.store.read(cx);
                    let ready = store.link == HarnessLink::Ready && store.harness_offers("harness_engine_accounts");
                    ready.then(|| this.store.update(cx, |s, cx| s.load_meters(true, cx)))
                }) else {
                    return;
                };
                if let Some(task) = task {
                    task.await;
                }
            }
        });
        Self { store, activity, open: None, expected, _poll: poll, _tick: tick_every(NOW_EVERY, cx), _observe: observe }
    }

    /// La lecture finie, le nombre de pastilles sert au prochain lancement.
    /// Le nombre de pastilles à l'écran, celles qui se remplissent encore comprises.
    pub fn count(&self, cx: &App) -> usize {
        let s = self.store.read(cx);
        let pending = !s.switching_harness() && s.meters_pending();
        if !pending && !s.switching_harness() && (s.link != HarnessLink::Ready || !s.harness_offers("harness_engine_accounts")) {
            return 0;
        }
        let groups = group_meters(shown_accounts(s.settings_engines(), &s.meter_accounts, &s.usage), inser_agents::now_ms()).len();
        if pending { groups.max(self.expected) } else { groups }
    }

    fn remember_count(&mut self, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        if s.link != HarnessLink::Ready || s.meters_pending() || !s.harness_offers("harness_engine_accounts") {
            return;
        }
        let shown = shown_accounts(s.settings_engines(), &s.meter_accounts, &s.usage);
        let count = group_meters(shown, inser_agents::now_ms()).len().min(MAX_COUNT);
        if count != self.expected {
            self.expected = count;
            // Stockage indisponible : le prochain lancement garde l'ancien nombre.
            let _ = inser_agents::persist::storage(cx).set_json(COUNT_KEY, &count);
        }
    }

    /// Ouverture ou fermeture de la carte d'un fournisseur : à l'ouverture, ses comptes et le
    /// journal sont relus s'ils ne sont plus frais.
    fn set_open(&mut self, provider: &str, targets: &[UsageTarget], open: bool, cx: &mut Context<Self>) {
        if open {
            self.open = Some(provider.to_string());
            for target in targets {
                let target = target.clone();
                self.store.update(cx, |s, cx| s.load_usage(target, false, cx).detach());
            }
            self.activity.update(cx, |s, cx| s.load_journal(false, cx).detach());
        } else if self.open.as_deref() == Some(provider) {
            self.open = None;
        }
        cx.notify();
    }
}

impl Render for UsageMeters {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let now = inser_agents::now_ms();
        let update = crate::sidebar::update_shown(cx);
        let s = self.store.read(cx);
        let room = crate::sidebar::meters_room(s.nav_width as f32, update);
        // Pendant une bascule de harness, les comptes restent les mêmes : les compteurs aussi.
        let offered = s.link == HarnessLink::Ready && s.harness_offers("harness_engine_accounts");
        let pending = !s.switching_harness() && s.meters_pending();
        if !offered && !pending && !s.switching_harness() {
            return div().into_any_element();
        }
        let groups = group_meters(shown_accounts(s.settings_engines(), &s.meter_accounts, &s.usage), now);
        // La première lecture : autant de pastilles qu'au dernier lancement, dont les places se
        // remplissent à mesure.
        let missing = if pending { self.expected.saturating_sub(groups.len()) } else { 0 };
        if groups.is_empty() && missing == 0 {
            return div().into_any_element();
        }
        // Les pourcentages, mesurés dans la police du pied : « 100 % » ou « — » n'ont pas la
        // largeur de « 5 % ».
        let labels: Vec<String> = groups
            .iter()
            .map(|g| busiest(&g.lead().view.windows, now).map_or_else(|| "—".to_string(), |(_, u)| percent(u)))
            .collect();
        // La police, la graisse rendue et la taille à l'échelle du rôle, celles du rendu : le style
        // de texte de la fenêtre n'est pas encore celui des ancêtres pendant `render`.
        let (font, size) = (LABEL.font(), LABEL.text_size(cx));
        let widths: Vec<f32> = labels
            .iter()
            .map(|text| {
                let run = TextRun { len: text.len(), font: font.clone(), color: t.fg.into(), background_color: None, underline: None, strikethrough: None };
                f32::from(window.text_system().shape_line(SharedString::from(text.clone()), size, &[run], None).width)
            })
            .collect();
        let with_labels = labels_shown(room, &[widths, vec![SKELETON_LABEL; missing]].concat());
        let this = cx.entity().downgrade();
        let mut pills = Vec::new();
        for (group, label) in groups.into_iter().zip(labels) {
            let lead = group.lead();
            let best = busiest(&lead.view.windows, now);
            let color = best.as_ref().map_or(t.fg_faint, |(_, u)| level_color(usage_level(*u), &t));
            let summary: SharedString = group_summary(&group, now).into();
            let open = self.open.as_deref() == Some(group.provider.as_str());
            let badge = badge_text(group.accounts.len());
            // La marque du premier compte : elle ne change pas quand l'anneau passe à un autre.
            let engine = group.accounts[0].engine.id.clone();
            let content = Card {
                provider: group.provider.clone(),
                engine: engine.clone(),
                title: match group.accounts.as_slice() {
                    [only] => only.engine.name.clone(),
                    [first, ..] => first.engine.provider_name.clone(),
                    [] => String::new(),
                }
                .into(),
                accounts: group
                    .accounts
                    .iter()
                    .map(|a| CardAccount {
                        tab: a.meter.key.clone(),
                        name: account_name(&a.meter.account.account).into(),
                        view: a.view.clone(),
                        read_error: a.read_error.clone(),
                    })
                    .collect(),
            };
            let targets: Vec<UsageTarget> = group.accounts.iter().map(|a| a.meter.target.clone()).collect();
            let (store, tab) = (self.store.clone(), lead.meter.key.clone());
            let provider = group.provider.clone();
            let pill = div()
                .id(ElementId::Name(format!("usage-meter-{provider}").into()))
                .test_support()
                .role(gpui_kit::Role::Button)
                .aria_label(summary)
                .aria_expanded(open)
                .flex()
                .flex_none()
                .h(px(32.0))
                .items_center()
                .gap(px(6.0))
                .rounded_full()
                .pl(px(PILL_PAD))
                .pr(px(if with_labels { LABEL_PAD } else { PILL_PAD }))
                .text_role(LABEL, cx)
                .text_color(if best.is_some() { t.fg } else { t.fg_muted })
                .cursor_pointer()
                .hover(move |s| s.bg(t.chrome_hover))
                .when(open, |d| d.bg(t.chrome_hover))
                .on_click(move |_, _, cx| open_usage_tab(&store, tab.clone(), cx))
                .child(
                    div()
                        .relative()
                        .size(px(RING))
                        .flex()
                        .items_center()
                        .justify_center()
                        // Anneau de 22 px : fond `hairline`, arc de la part consommée dans la teinte du niveau.
                        .child(progress_ring(
                            best.as_ref().map_or(0.0, |(_, u)| (*u / 100.0) as f32),
                            px(2.0),
                            false,
                            color,
                            t.hairline,
                        ))
                        .child(provider_icon(&engine, 12.0, t.fg_soft, cx))
                        // Plusieurs comptes : leur nombre, sur le coin bas droit de l'anneau.
                        .when_some(badge, |d, count| {
                            d.child(
                                div()
                                    .absolute()
                                    .right(px(-BADGE_OUT))
                                    .bottom(px(-BADGE_OUT))
                                    .h(px(BADGE))
                                    .min_w(px(BADGE))
                                    .px(px(2.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .bg(t.raised)
                                    .text_role(BADGE_TEXT, cx)
                                    .text_color(t.fg)
                                    .child(count),
                            )
                        }),
                )
                // Masqué, le pourcentage reste dans le nom accessible (`summary`) et la carte.
                .when(with_labels, |d| d.child(label));
            let (activity, store, this) = (self.activity.clone(), self.store.clone(), this.clone());
            pills.push(
                HoverCard::new(ElementId::Name(format!("usage-card-{provider}").into()))
                    .anchor(Anchor::BottomLeft)
                    .appearance(false)
                    .open_delay(OPEN_DELAY)
                    .close_delay(CLOSE_DELAY)
                    .trigger(pill)
                    .content(move |_, window, cx| card(&content, &activity, &store, window, cx))
                    .on_open_change(move |open, _, cx| {
                        this.update(cx, |this, cx| this.set_open(&provider, &targets, *open, cx)).ok();
                    }),
            );
        }
        // Une seule rangée, jamais repliée : au-delà de ce que tient la barre à sa largeur
        // minimale (quatre anneaux), elle défile plutôt que de déborder.
        div()
            .id("usage-meters")
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(PILL_GAP))
            .overflow_x_scroll()
            .children(pills)
            .children((0..missing).map(|i| meter_skeleton(i, with_labels, cx)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // les pourcentages s'affichent tant que toutes les pastilles tiennent sur une ligne, sinon
    // les anneaux seuls ; le seuil suit le nombre de compteurs et la largeur des libellés
    #[test]
    fn pourcentages_masques_quand_la_barre_est_etroite() {
        use crate::sidebar::meters_room;
        use inser_agents::store::NAV_WIDTH;
        let (min, max) = (NAV_WIDTH.min as f32, NAV_WIDTH.max as f32);
        // Pastilles : 40 px plus le libellé ; anneau seul, 30 px.
        assert_eq!(pill_width(Some(30.0)), 70.0);
        assert_eq!(pill_width(None), 30.0);
        // Aucun compteur : rien à masquer.
        assert!(labels_shown(meters_room(min, false), &[]));
        // Un compteur, même « 100 % » : il tient à la largeur minimale.
        assert!(labels_shown(meters_room(min, false), &[40.0]));
        // Deux (« 51 % », « 28 % ») : affichés dès la largeur minimale (le pied n'a plus que la roue).
        assert!(labels_shown(meters_room(min, false), &[32.0, 32.0]));
        assert!(labels_shown(meters_room(max, false), &[32.0, 32.0]));
        // Le seuil est exact : la rangée pile à la place tient, un pixel de plus non.
        let room = meters_room(260.0, false);
        let w = (room - 2.0 * pill_width(Some(0.0)) - PILL_GAP) / 2.0;
        assert!(labels_shown(room, &[w, w]));
        assert!(!labels_shown(room, &[w, w + 1.0]));
        // Trois compteurs : affichés à la largeur maximale, masqués à la minimale.
        assert!(labels_shown(meters_room(max, false), &[32.0, 32.0, 32.0]));
        assert!(!labels_shown(meters_room(min, false), &[32.0, 32.0, 32.0]));
        // Largeur minimale : cinq anneaux tiennent sur la rangée, pas six (elle défile alors).
        assert!(5.0 * pill_width(None) + 4.0 * PILL_GAP <= meters_room(min, false));
        assert!(6.0 * pill_width(None) + 5.0 * PILL_GAP > meters_room(min, false));
        // Une barre plus étroite que ses marges ne donne pas de place négative.
        assert_eq!(meters_room(10.0, false), 0.0);
        // Le bouton de mise à jour prend sa place : à la largeur minimale, les pourcentages se
        // retirent plutôt que d'être coupés, et quatre pastilles tiennent encore.
        assert!(!labels_shown(meters_room(min, true), &[32.0, 32.0]));
        assert!(labels_shown(meters_room(max, true), &[32.0, 32.0]));
        assert!(rings_width(4) <= meters_room(min, true));
    }

    const NOW: i64 = 1_800_000_000_000;

    #[test]
    fn ce_qui_est_commun_se_dit_une_fois() {
        assert_eq!(shared(["max", "max"]), Some("max"));
        assert_eq!(shared(["max", "pro"]), None);
        assert_eq!(shared([None::<String>, None]), Some(None));
        assert_eq!(shared(Vec::<u8>::new()), None);
    }

    /// Le registre réel, réduit à ses deux moteurs à comptes.
    fn engines() -> Vec<EngineDescriptor> {
        serde_json::from_value(serde_json::json!([
            { "id": "codex", "name": "Codex", "logo": "openai", "provider": "chatgpt", "providerName": "ChatGPT",
              "accounts": true, "modeNames": {}, "trial": false, "isolation": "kernel", "apiEndpoints": [] },
            { "id": "claude", "name": "Claude Code", "logo": "anthropic", "provider": "claude", "providerName": "Claude",
              "accounts": true, "modeNames": {}, "trial": false, "isolation": "kernel", "apiEndpoints": [] }
        ]))
        .unwrap_or_else(|e| panic!("registre : {e}"))
    }

    fn listed(id: &str, label: Option<&str>) -> ListedAccount {
        serde_json::from_value(serde_json::json!({ "id": id, "label": label })).unwrap_or_else(|e| panic!("compte : {e}"))
    }

    /// Une vue de compte connecté ; `used` : la part de sa fenêtre de 7 jours, `None` sans relevé.
    fn view(used: Option<f64>) -> AccountView {
        let windows = match used {
            Some(u) => serde_json::json!([{ "id": "seven_day", "limit": "seven_day", "minutes": 10080, "used": u, "resetsAtMs": NOW + 3_600_000 }]),
            None => serde_json::json!([]),
        };
        serde_json::from_value(serde_json::json!({
            "provider": "claude", "connected": true, "plan": "max", "windows": windows, "live": true,
            "observedAtMs": NOW, "runtime": { "state": "ready" }
        }))
        .unwrap_or_else(|e| panic!("vue de compte : {e}"))
    }

    fn slot(view: AccountView) -> UsageSlot {
        UsageSlot { view: Some(view), error: None, loading: false, at: Some(NOW) }
    }

    /// Un moteur et ses comptes listés, chacun avec son relevé (`None` : pas encore lu).
    type Book<'a> = (&'a str, Vec<(ListedAccount, Option<UsageSlot>)>);

    /// Les pastilles de `accounts`.
    fn groups(accounts: &[Book]) -> Vec<Group> {
        let engines = engines();
        let mut lists = BTreeMap::new();
        let mut usage = HashMap::new();
        for (engine, list) in accounts {
            lists.insert(engine.to_string(), list.iter().map(|(a, _)| a.clone()).collect::<Vec<_>>());
        }
        for meter in meters_of(&engines, &lists) {
            let list = accounts.iter().find(|(engine, _)| *engine == meter.engine).map(|(_, l)| l);
            if let Some((_, Some(slot))) = list.and_then(|l| l.iter().find(|(a, _)| a.account.id == meter.account.account.id)) {
                usage.insert(meter.key.clone(), slot.clone());
            }
        }
        group_meters(shown_accounts(&engines, &lists, &usage), NOW)
    }

    fn lines(group: &Group) -> Vec<String> {
        group_summary(group, NOW).lines().map(str::to_string).collect()
    }

    // un compte par fournisseur : une pastille chacun, sans badge, dans l'ordre du registre, et
    // l'info-bulle d'aujourd'hui
    #[test]
    fn un_compte_par_fournisseur() {
        let g = groups(&[
            ("codex", vec![(listed("default", None), Some(slot(view(Some(12.0)))))]),
            ("claude", vec![(listed("default", None), Some(slot(view(Some(37.0)))))]),
        ]);
        assert_eq!(g.iter().map(|g| (g.provider.as_str(), g.accounts.len())).collect::<Vec<_>>(), [("chatgpt", 1), ("claude", 1)]);
        assert_eq!(badge_text(g[1].accounts.len()), None);
        assert_eq!(lines(&g[0]), ["ChatGPT usage · 12% over 7 days"]);
        assert_eq!(lines(&g[1]), ["Claude usage · 37% over 7 days"]);
    }

    // plusieurs comptes : une pastille, leur nombre en badge, l'anneau sur le plus consommé, une
    // ligne par compte dans le nom accessible (les libellés d'avant le regroupement)
    #[test]
    fn plusieurs_comptes_une_pastille() {
        let two = |cli: f64, personal: f64| {
            groups(&[
                ("codex", vec![(listed("default", None), Some(slot(view(Some(12.0)))))]),
                (
                    "claude",
                    vec![
                        (listed("cli", None), Some(slot(view(Some(cli))))),
                        (listed("personal-4k9m2x", Some("personal")), Some(slot(view(Some(personal))))),
                    ],
                ),
            ])
        };
        let g = two(37.0, 9.0);
        assert_eq!(g.len(), 2);
        let claude = &g[1];
        assert_eq!(claude.accounts.len(), 2);
        assert_eq!(badge_text(claude.accounts.len()).as_deref(), Some("2"));
        assert_eq!(lines(claude), ["Claude · CLI sign-in usage · 37% over 7 days", "Claude · personal usage · 9% over 7 days"]);
        assert_eq!(claude.lead().meter.key, "claude|a:cli");
        // L'autre compte devient le plus contraint : l'anneau le suit, l'ordre des lignes reste.
        let g = two(37.0, 81.0);
        assert_eq!(g[1].lead().meter.key, "claude|a:personal-4k9m2x");
        assert_eq!(lines(&g[1])[0], "Claude · CLI sign-in usage · 37% over 7 days");
        // À égalité, le premier.
        assert_eq!(two(40.0, 40.0)[1].lead, 0);
        // Le fournisseur à un compte n'est pas touché.
        assert_eq!(lines(&g[0]), ["ChatGPT usage · 12% over 7 days"]);
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(
                lines(&two(37.0, 9.0)[1]),
                ["Usage de Claude · Login du CLI : 37 %, fenêtre 7 jours", "Usage de Claude · personal : 9 %, fenêtre 7 jours"]
            );
        });
    }

    // un compte sans relevé ne cache jamais un compte lu ; tous sans relevé : le premier, « — »
    #[test]
    fn un_compte_sans_releve() {
        let g = groups(&[(
            "claude",
            vec![(listed("cli", None), Some(slot(view(None)))), (listed("perso", Some("personal")), Some(slot(view(Some(9.0)))))],
        )]);
        assert_eq!(g[0].accounts.len(), 2);
        assert_eq!(g[0].lead, 1);
        let l = lines(&g[0]);
        assert!(l[0].starts_with("Claude · CLI sign-in usage unavailable · "), "{l:?}");
        assert_eq!(l[1], "Claude · personal usage · 9% over 7 days");
        // Remise à zéro passée : plus de relevé non plus.
        let mut reset = view(Some(95.0));
        reset.windows[0].resets_at_ms = Some(NOW - 1);
        assert_eq!(lead_index([&reset, &view(Some(3.0))], NOW), 1);
        // Aucun relevé : le premier compte, sans pourcentage.
        assert_eq!(lead_index([&view(None), &view(None)], NOW), 0);
        assert_eq!(lead_index(std::iter::empty::<&AccountView>(), NOW), 0);
    }

    // un compte en erreur ou déconnecté parmi plusieurs : relecture refusée, il garde sa place et
    // sa dernière vue ; déconnecté ou jamais lu, il n'est ni compté ni montré
    #[test]
    fn un_compte_en_erreur_ou_deconnecte() {
        let refused = UsageSlot { error: Some("harness injoignable".into()), ..slot(view(Some(50.0))) };
        let quota_error = AccountView { error: Some("Claude Code ne donne pas les quotas de ce compte".into()), ..view(None) };
        let signed_out = AccountView { connected: false, ..view(Some(99.0)) };
        let g = groups(&[(
            "claude",
            vec![
                (listed("cli", None), Some(refused)),
                (listed("a", Some("quota")), Some(slot(quota_error))),
                (listed("b", Some("signed out")), Some(slot(signed_out))),
                (listed("c", Some("not read yet")), None),
            ],
        )]);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].accounts.len(), 2);
        assert_eq!(badge_text(g[0].accounts.len()).as_deref(), Some("2"));
        assert_eq!(g[0].accounts[0].read_error.as_deref(), Some("harness injoignable"));
        assert_eq!(g[0].lead, 0);
        assert_eq!(
            lines(&g[0]),
            ["Claude · CLI sign-in usage · 50% over 7 days", "Claude · quota usage unavailable · Claude Code ne donne pas les quotas de ce compte"]
        );
        // Plus aucun compte montré : plus de pastille (Bash, harness sans comptes).
        let none = groups(&[("claude", vec![(listed("cli", None), None)])]);
        assert!(none.is_empty());
        assert!(group_meters(vec![], NOW).is_empty());
    }

    // le badge : rien pour un compte, le nombre jusqu'à neuf, « 9+ » au-delà ; le nom accessible
    // garde toutes les lignes
    #[test]
    fn badge_plafonne() {
        assert_eq!(badge_text(0), None);
        assert_eq!(badge_text(1), None);
        assert_eq!(badge_text(2).as_deref(), Some("2"));
        assert_eq!(badge_text(9).as_deref(), Some("9"));
        assert_eq!(badge_text(10).as_deref(), Some("9+"));
        assert_eq!(badge_text(120).as_deref(), Some("9+"));
        let many: Vec<_> = (0..12).map(|i| (listed(&format!("a{i}"), Some(&format!("account {i}"))), Some(slot(view(Some(i as f64)))))).collect();
        let g = groups(&[("claude", many)]);
        assert_eq!(g[0].accounts.len(), 12);
        assert_eq!(badge_text(g[0].accounts.len()).as_deref(), Some("9+"));
        assert_eq!(lines(&g[0]).len(), 12);
        assert_eq!(g[0].lead, 11);
    }

    // deux moteurs d'un même fournisseur : une pastille, un compte de même clé compté une fois
    #[test]
    fn un_fournisseur_deux_moteurs() {
        let mut engines = engines();
        let mut bis = engines[1].clone();
        bis.id = "claude-bis".into();
        engines.push(bis);
        let mut lists = BTreeMap::new();
        lists.insert("claude".to_string(), vec![listed("cli", None), listed("perso", Some("personal"))]);
        lists.insert("claude-bis".to_string(), vec![listed("cli", None)]);
        let usage: HashMap<String, UsageSlot> =
            [("claude|a:cli".to_string(), slot(view(Some(5.0)))), ("claude|a:perso".to_string(), slot(view(Some(6.0))))].into_iter().collect();
        let g = group_meters(shown_accounts(&engines, &lists, &usage), NOW);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].accounts.iter().map(|a| a.meter.key.as_str()).collect::<Vec<_>>(), ["claude|a:cli", "claude|a:perso"]);
    }

    #[test]
    fn l_info_bulle_dit_la_fenetre_ou_la_raison() {
        let view: AccountView = serde_json::from_value(serde_json::json!({
            "provider": "anthropic", "connected": true, "windows": [], "live": true,
            "runtime": { "state": "ready" }
        }))
        .unwrap_or_else(|_| panic!("vue de compte"));
        let text = meter_summary("Anthropic", &view, 0);
        assert!(text.starts_with("Anthropic usage unavailable · "), "{text}");
    }
}
