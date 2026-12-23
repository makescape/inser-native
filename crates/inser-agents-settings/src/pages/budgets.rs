//! Page « Budgets » (`settings/BudgetsPage.tsx`) : le budget partagé d'une tâche coordinatrice
//! (`harness_budget_pool`, `harness_budget_set`), derrière le drapeau `orchestration.pool`. Il
//! couvre la tâche, ses travailleurs et leurs sous-agents ; deux plafonds facultatifs, en jetons et
//! en dollars (coût API équivalent du harness). Le contrat n'a ni budget par défaut ni budget de
//! tâche seule : sans plafond, rien n'est limité. La consommation vient du journal du coordinateur.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Rgba, SharedString, Styled as _,
    Subscription, Window, div, px, relative,
};
use gpui_kit::{InteractiveElement as _, StatefulInteractiveElement as _};
use inser_agents::derive::newest_first;
use inser_agents::harness::{FlagSource, PoolView, TaskState};
use inser_agents::settings::budgets::{
    CeilingDraft, Limit, Usage, UsageLevel, WARNING_RATIO, budget_read_only, draft_of, draft_value, pool_block, usage_line, usage_of,
};
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::settings_ui::{
    Button, FieldSelect, SelectOption, Tone, failed, field, group, page_head, pending, row, row_icon_button, section, selectable,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::appearance::FONT_MONO;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _, size};
use inser_ui::{Tokens, TokensExt as _};

use super::providers::refresh_button;
use super::usage_activity::{info_box, prose};
use crate::controls::segmented;

fn help() -> &'static str {
    tr(
        "Limits apply to the coordinator, its workers and their subagents. If a limit is reached, raise it before starting another turn.",
        "Des plafonds partagés par une session coordinatrice, ses travailleurs et leurs sous-agents. Plafond atteint, plus rien ne démarre tant qu'il n'est pas relevé.",
    )
}

// ---------- logique de la vue (pure) ----------

/// Saisie illisible : plafond choisi, texte non vide qui ne se lit pas.
pub fn draft_invalid(d: &CeilingDraft, limit: Limit) -> bool {
    d.on && !d.text.trim().is_empty() && draft_value(d, limit).is_err()
}

/// Ce qu'« Enregistrer » enverrait : `None` tant qu'une saisie est illisible ou que rien ne change.
pub fn draft_change(pool: &PoolView, tokens: &CeilingDraft, usd: &CeilingDraft) -> Option<(Option<u64>, Option<f64>)> {
    let next_tokens = draft_value(tokens, Limit::Tokens).ok()?;
    let next_usd = draft_value(usd, Limit::Usd).ok()?;
    let tokens = next_tokens.map(|n| n as u64);
    (tokens != pool.tokens || next_usd != pool.usd).then_some((tokens, next_usd))
}

/// L'état d'admission au pied du formulaire.
pub fn admission_text(pool: &PoolView) -> (String, bool) {
    match pool_block(pool) {
        Some(why) => (tr_format!("New turns blocked: {why}.", "Nouveaux tours refusés : {why}."), true),
        None if pool.tokens.is_some() || pool.usd.is_some() => (tr("New turns allowed.", "Nouveaux tours admis.").into(), false),
        None => (tr("No limits set.", "Aucun plafond : rien n'est limité.").into(), false),
    }
}

/// La phrase sous la barre : la ligne de consommation, et le seuil franchi.
pub fn meter_text(u: &Usage, limit: Limit) -> String {
    let mut line = usage_line(u, limit);
    match u.level {
        UsageLevel::Warn => line.push_str(tr(" · over 80%", " · plus de 80 %")),
        UsageLevel::Over => line.push_str(tr(" · limit reached", " · plafond atteint")),
        _ => {}
    }
    line
}

/// La phrase du drapeau éteint (sans le nom en mono, posé à part).
pub fn pool_flag_tail(source: FlagSource, rpc: Option<u32>) -> String {
    let default = if source == FlagSource::Default { tr(" (the default)", " (son défaut)") } else { "" };
    let env = inser_agents::settings::flags::flags_env(rpc);
    let harness = inser_agents::settings::flags::harness_name(rpc);
    tr_format!(
        ", disabled on this machine{default}. Enable it in flags.json or {env}, then restart {harness}.",
        ", éteint sur cette machine{default}. Il s'allume dans flags.json ou {env}, puis {harness} se relance."
    )
}

fn fill(level: UsageLevel, t: &Tokens) -> Rgba {
    match level {
        UsageLevel::None => t.fg_faint,
        UsageLevel::Ok => t.fg_muted,
        UsageLevel::Warn => t.diag_warning,
        UsageLevel::Over => t.diag_error,
    }
}

// ---------- vue ----------

pub struct BudgetsPage {
    store: Entity<AgentsStore>,
    chosen: Option<String>,
    /// Tâche dont le budget a été demandé, et plafonds d'où partent les saisies.
    loaded: Option<String>,
    seen: Option<(Option<u64>, Option<f64>)>,
    tokens: CeilingDraft,
    usd: CeilingDraft,
    tokens_input: Entity<InputState>,
    usd_input: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl BudgetsPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let tokens_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("e.g. 2000000", "ex. 2 000 000")));
        let usd_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("e.g. 25.00", "ex. 25,00")));
        let subscriptions = vec![
            cx.observe_in(&store, window, |this, _, window, cx| this.sync(window, cx)),
            cx.subscribe(&tokens_input, |this, input, ev: &InputEvent, cx| {
                // Entrée envoie le formulaire des plafonds (`<form onSubmit>`).
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.submit(cx);
                } else if matches!(ev, InputEvent::Change) {
                    this.tokens.text = input.read(cx).value().to_string();
                    cx.notify();
                }
            }),
            cx.subscribe(&usd_input, |this, input, ev: &InputEvent, cx| {
                // Entrée envoie le formulaire des plafonds (`<form onSubmit>`).
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.submit(cx);
                } else if matches!(ev, InputEvent::Change) {
                    this.usd.text = input.read(cx).value().to_string();
                    cx.notify();
                }
            }),
        ];
        let s = store.clone();
        cx.defer(move |cx| s.update(cx, |s, cx| s.load_flags(false, cx)).detach());
        let mut this = Self {
            store,
            chosen: None,
            loaded: None,
            seen: None,
            tokens: CeilingDraft::default(),
            usd: CeilingDraft::default(),
            tokens_input,
            usd_input,
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    /// Enregistre les plafonds saisis s'ils sont lisibles et changent quelque chose.
    fn submit(&mut self, cx: &mut Context<Self>) {
        // Le store revérifie l'annonce ; ici, Entrée ne tente rien sur une page en lecture seule.
        if !self.store.read(cx).budget_editable() {
            return;
        }
        let Some(id) = self.task_id(cx) else { return };
        let Some(slot) = self.store.read(cx).budgets.get(&id).cloned() else { return };
        let Some(pool) = slot.pool.as_ref() else { return };
        if slot.saving {
            return;
        }
        if let Some((tokens, usd)) = draft_change(pool, &self.tokens, &self.usd) {
            self.store.update(cx, |s, cx| s.set_budget(&id, tokens, usd, cx)).detach();
        }
    }

    /// La tâche montrée : la choisie si elle existe encore, sinon la plus récente.
    fn task_id(&self, cx: &App) -> Option<String> {
        let s = self.store.read(cx);
        match &self.chosen {
            Some(id) if s.tasks.contains_key(id) => Some(id.clone()),
            _ => newest_first(s.tasks.values()).first().map(|t| t.task_id.clone()),
        }
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.task_id(cx);
        if task != self.loaded {
            self.loaded = task.clone();
            self.seen = None;
            if let Some(id) = task.clone() {
                let s = self.store.clone();
                cx.defer(move |cx| s.update(cx, |s, cx| s.load_budget(&id, false, cx)).detach());
            }
        }
        // Plafonds changés côté harness (enregistrés, ou par une autre fenêtre) : la saisie repart d'eux.
        let pool = task.and_then(|id| self.store.read(cx).budgets.get(&id).and_then(|b| b.pool.clone()));
        if let Some(pool) = pool {
            let now = (pool.tokens, pool.usd);
            if self.seen != Some(now) {
                self.seen = Some(now);
                self.tokens = draft_of(pool.tokens.map(|n| n as f64), Limit::Tokens);
                self.usd = draft_of(pool.usd, Limit::Usd);
                let (tt, ut) = (self.tokens.text.clone(), self.usd.text.clone());
                self.tokens_input.update(cx, |i, cx| i.set_value(tt, window, cx));
                self.usd_input.update(cx, |i, cx| i.set_value(ut, window, cx));
            }
        }
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn ceiling_row(&self, limit: Limit, label: &'static str, description: &'static str, pool: &PoolView, editable: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let draft = if limit == Limit::Tokens { &self.tokens } else { &self.usd };
        let input = if limit == Limit::Tokens { &self.tokens_input } else { &self.usd_input };
        let usage = usage_of(pool, limit);
        let invalid = draft_invalid(draft, limit);
        let id = if limit == Limit::Tokens { "agents-budget-tokens" } else { "agents-budget-usd" };
        let this = cx.entity();
        let choice = segmented(
            id,
            &draft.on,
            vec![(false, tr("None", "Aucun").into()), (true, tr("Limit", "Plafond").into())],
            move |on, _, cx| {
                this.update(cx, |p, cx| {
                    if limit == Limit::Tokens {
                        p.tokens.on = on;
                    } else {
                        p.usd.on = on;
                    }
                    cx.notify();
                })
            },
            cx,
        );
        let meter: AnyElement = match usage.ratio {
            None => div().mt(px(6.0)).text_role(typography::DESCRIPTION.tabular(), cx).text_color(t.fg_soft).child(tr_format!("{} used", "Consommé : {}", usage_line(&usage, limit))).into_any_element(),
            Some(ratio) => {
                let color = match usage.level {
                    UsageLevel::Over => t.diag_error,
                    UsageLevel::Warn => t.diag_warning,
                    _ => t.fg_soft,
                };
                div()
                    .mt(px(8.0))
                    .max_w(px(340.0))
                    .child(
                        div()
                            .relative()
                            .h(px(4.0))
                            .overflow_hidden()
                            .rounded_full()
                            .bg(t.hairline)
                            .child(div().absolute().top_0().bottom_0().left_0().rounded_full().bg(fill(usage.level, &t)).w(relative(ratio.min(1.0) as f32)))
                            .child(div().absolute().top_0().bottom_0().w(px(1.0)).bg(t.fg_faint).left(relative(WARNING_RATIO as f32))),
                    )
                    .child(div().mt(px(4.0)).text_role(typography::DESCRIPTION.tabular(), cx).text_color(color).child(meter_text(&usage, limit)))
                    .into_any_element()
            }
        };
        row()
            .items_start()
            .py(px(12.0))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(div().text_color(t.fg).child(label))
                    .child(div().mt(px(1.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(description))
                    .child(meter)
                    .when(!usage.complete, |d| {
                        let (incomplete_id, incomplete) = if limit == Limit::Tokens {
                            ("budget-tokens-incomplete", tr(
                                "Some usage was not measured. The total is a lower bound. If a token limit is set, new turns are blocked.",
                                "Une partie n'a pas été mesurée : le total est un minimum, et un plafond en jetons refuse tout nouveau tour.",
                            ))
                        } else {
                            ("budget-usd-incomplete", tr(
                                "Some prices are unknown. The cost is a lower bound. If a dollar limit is set, new turns are blocked.",
                                "Une partie n'a pas de prix connu : le coût est un minimum, et un plafond en dollars refuse tout nouveau tour.",
                            ))
                        };
                        d.child(
                            div()
                                .id(incomplete_id)
                                .role(gpui_kit::Role::Label)
                                .aria_label(incomplete)
                                .mt(px(4.0))
                                .text_role(typography::DESCRIPTION, cx)
                                .text_color(t.diag_warning)
                                .child(incomplete),
                        )
                    }),
            )
            .when(editable, |row| row.child(div().flex_none().flex().flex_col().items_end().gap(px(6.0)).child(choice).when(draft.on, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .w(px(132.0))
                                .font_family(FONT_MONO)
                                .rounded(px(6.0))
                                .when(invalid, |d| d.border_1().border_color(t.diag_error))
                                .child(field(input, window, cx)),
                        )
                        .child(div().w(px(44.0)).text_size(typography::scaled(size::XS, cx)).text_color(t.fg_faint).child(if limit == Limit::Tokens { tr("tokens", "jetons") } else { "$" })),
                )
            })))
            .into_any_element()
    }

    fn ceilings(&self, task_id: &str, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let slot = self.store.read(cx).budgets.get(task_id).cloned().unwrap_or_default();
        let id = task_id.to_string();
        let Some(pool) = slot.pool.clone() else {
            let store = self.store.clone();
            let body = match &slot.error {
                Some(e) => failed("budget-retry", tr("Budget rejected", "Budget refusé"), e, move |_, _, cx| store.update(cx, |s, cx| s.load_budget(&id, true, cx)).detach(), cx),
                None => pending(tr("Loading budget…", "Lecture du budget…"), cx),
            };
            return section("agents-budget-ceilings", tr("Limits", "Plafonds"), None, false, group([body], cx), cx).into_any_element();
        };
        let busy = slot.loading || slot.saving;
        let store = self.store.clone();
        let reload_id = id.clone();
        let aside = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(tr("no limits by default", "par défaut : aucun"))
            .child(refresh_button("budget-reload", tr("Refresh budget", "Relire le budget"), slot.loading, busy, move |_, _, cx| {
                store.update(cx, |s, cx| s.load_budget(&reload_id, true, cx)).detach()
            }, cx))
            .into_any_element();

        let change = draft_change(&pool, &self.tokens, &self.usd);
        let (status, blocked) = admission_text(&pool);
        let any = pool.tokens.is_some() || pool.usd.is_some();
        // AC-5.1 : relu à chaque rendu ; sans `harness_budget_set` annoncé, rien ne s'édite.
        let editable = self.store.read(cx).budget_editable();
        let mut rows = vec![
            self.ceiling_row(Limit::Tokens, tr("Tokens", "Jetons"), tr(
                "All tokens reported by engines, including input, cached and output tokens.",
                "Tous les jetons que les moteurs rapportent : entrée, cache et sortie.",
            ), &pool, editable, window, cx),
            self.ceiling_row(
                Limit::Usd,
                tr("Dollars", "Dollars"),
                tr(
                    "Equivalent API cost based on harness pricing. Subscriptions are not billed by usage.",
                    "Coût API équivalent, d'après la table de prix du harness ; un abonnement n'est pas facturé à l'usage.",
                ),
                &pool,
                editable,
                window,
                cx,
            ),
        ];
        if !editable {
            let note = budget_read_only();
            rows.push(
                row()
                    .min_h(px(40.0))
                    .py(px(6.0))
                    .child(
                        div()
                            .id("budget-read-only")
                            .role(gpui_kit::Role::Label)
                            .aria_label(note)
                            .min_w_0()
                            .flex_1()
                            .text_role(typography::DESCRIPTION, cx)
                            .text_color(t.fg_muted)
                            .child(note)
                            .test_support(),
                    )
                    .into_any_element(),
            );
        }
        // Le refus d'écriture du store répète la note de lecture seule : une seule fois.
        if let Some(refused) = slot.action_error.clone().filter(|e| editable || e != budget_read_only()) {
            let store = self.store.clone();
            let did = id.clone();
            rows.push(
                row()
                    .min_h(px(40.0))
                    .py(px(6.0))
                    .child(div().min_w_0().flex_1().text_role(typography::DESCRIPTION, cx).text_color(t.diag_error).child(selectable("budget-refused", &refused, cx)))
                    .child(row_icon_button("budget-dismiss", Lucide::X, tr("Dismiss", "Masquer"), false, move |_, _, cx| {
                        store.update(cx, |s, cx| s.dismiss_budget_error(&did, cx))
                    }, cx))
                    .into_any_element(),
            );
        }
        let (s1, s2) = (self.store.clone(), self.store.clone());
        let (id1, id2) = (id.clone(), id.clone());
        rows.push(
            row()
                .min_h(px(44.0))
                .child(div().min_w_0().flex_1().text_role(typography::DESCRIPTION, cx).text_color(if blocked { t.diag_error } else { t.fg_muted }).child(status))
                .when(editable && any, |d| {
                    d.child(
                        Button::new("budget-clear")
                            .tone(Tone::Ghost)
                            .label(tr("Remove limits", "Retirer les plafonds"))
                            .title(tr("Remove both limits and keep usage totals", "Lève les deux plafonds ; la consommation reste"))
                            .disabled(slot.saving)
                            .on_click(move |_, _, cx| s1.update(cx, |s, cx| s.set_budget(&id1, None, None, cx)).detach()),
                    )
                })
                .when(editable, |d| {
                    d.child(
                        Button::new("budget-save")
                            .tone(Tone::Raised)
                            .label(if slot.saving { tr("Saving…", "Enregistrement…") } else { tr("Save", "Enregistrer") })
                            .disabled(slot.saving || change.is_none())
                            .on_click(move |_, _, cx| {
                                if let Some((tokens, usd)) = change {
                                    s2.update(cx, |s, cx| s.set_budget(&id2, tokens, usd, cx)).detach();
                                }
                            }),
                    )
                })
                .into_any_element(),
        );
        section("agents-budget-ceilings", tr("Limits", "Plafonds"), Some(aside), false, group(rows, cx), cx).into_any_element()
    }
}

impl Render for BudgetsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let list = newest_first(s.tasks.values());
        let titles = s.titles();
        let pool_flag = s.flags.flags.as_ref().and_then(|f| f.iter().find(|f| f.name == "orchestration.pool").cloned());
        let task_id = self.task_id(cx);

        let mut page = div().child(page_head("Budgets", help(), None, cx));
        if let Some(flag) = pool_flag.filter(|f| !f.on) {
            let store = self.store.clone();
            page = page.child(
                div().mb(px(24.0)).child(info_box(
                    prose(&[(tr("Shared budgets require the feature flag ", "Le budget partagé est derrière le drapeau "), false), ("orchestration.pool", true), (&pool_flag_tail(flag.source, self.store.read(cx).rpc_protocol), false)], cx),
                    Some(
                        Button::new("budget-flags")
                            .tone(Tone::Ghost)
                            .icon(Lucide::ArrowUpRight)
                            .label(tr("Feature flags", "Drapeaux"))
                            .on_click(move |_, _, cx| store.update(cx, |s, cx| s.show_settings_page(SettingsPage::Named(NamedPage::Flags), cx)))
                            .into_any_element(),
                    ),
                    cx,
                )),
            );
        }

        let task_row: AnyElement = if list.is_empty() {
            pending(tr("No sessions. Shared budgets belong to coordinator sessions.", "Aucune session : un budget partagé appartient à une session coordinatrice."), cx)
        } else {
            let options = list
                .iter()
                .map(|task| {
                    let title = titles.get(&task.task_id).cloned().unwrap_or_else(|| task.task_id.clone());
                    let closed = if task.state == TaskState::Closed { tr(" (closed)", " (fermée)") } else { "" };
                    SelectOption::new(task.task_id.clone(), format!("{title}{closed}"))
                })
                .collect();
            let this = cx.entity();
            row()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(div().text_color(t.fg).child("Session"))
                        .child(div().mt(px(1.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(
                            tr(
                                "The coordinator owns the budget. Workers share it.",
                                "Le budget appartient au coordinateur ; un travailleur n'en a pas à lui.",
                            ),
                        )),
                )
                .child(
                    div().max_w(px(320.0)).child(
                        FieldSelect::new("agents-budget-task-select", options, task_id.clone().map(SharedString::from), move |v, w, cx| {
                            let v = v.to_string();
                            this.update(cx, |p, cx| {
                                p.chosen = Some(v);
                                p.sync(w, cx);
                            })
                        })
                        .width(px(320.0)),
                    ),
                )
                .into_any_element()
        };
        page = page.child(section("agents-budget-task", tr("Coordinator session", "Session coordinatrice"), None, true, group([task_row], cx), cx));
        if let Some(id) = task_id {
            page = page.child(self.ceilings(&id, window, cx));
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(tokens: Option<u64>, usd: Option<f64>) -> PoolView {
        PoolView { tokens, usd, known_tokens: 0, known_usd: 0.0, tokens_complete: true, usd_complete: true }
    }

    fn draft(on: bool, text: &str) -> CeilingDraft {
        CeilingDraft { on, text: text.into() }
    }

    #[test]
    fn enregistrer_seulement_un_changement_lisible() {
        let p = pool(Some(1_000), None);
        assert_eq!(draft_change(&p, &draft(true, "1 000"), &draft(false, "")), None);
        assert_eq!(draft_change(&p, &draft(true, "2 000"), &draft(false, "")), Some((Some(2_000), None)));
        assert_eq!(draft_change(&p, &draft(true, "deux"), &draft(false, "")), None);
        assert_eq!(draft_change(&p, &draft(false, "1 000"), &draft(true, "12,5")), Some((None, Some(12.5))));
        assert!(draft_invalid(&draft(true, "abc"), Limit::Tokens));
        assert!(!draft_invalid(&draft(true, "  "), Limit::Tokens));
        assert!(!draft_invalid(&draft(false, "abc"), Limit::Usd));
    }

    #[test]
    fn admission_et_consommation() {
        assert_eq!(admission_text(&pool(None, None)), ("No limits set.".into(), false));
        assert_eq!(admission_text(&pool(Some(10), None)), ("New turns allowed.".into(), false));
        let mut over = pool(Some(10), None);
        over.known_tokens = 10;
        assert_eq!(admission_text(&over), ("New turns blocked: token limit reached.".into(), true));
        assert!(meter_text(&usage_of(&over, Limit::Tokens), Limit::Tokens).ends_with(" · limit reached"));
        let mut warn = pool(Some(10), None);
        warn.known_tokens = 8;
        assert!(meter_text(&usage_of(&warn, Limit::Tokens), Limit::Tokens).ends_with(" · over 80%"));
        assert!(pool_flag_tail(FlagSource::Default, Some(4)).contains("(the default)"));
        assert!(!pool_flag_tail(FlagSource::File, Some(4)).contains("(the default)"));
        assert_eq!(
            pool_flag_tail(FlagSource::File, Some(4)),
            ", disabled on this machine. Enable it in flags.json or ORCHARNESS_KERNEL_FLAGS, then restart orcharness."
        );
        assert_eq!(
            pool_flag_tail(FlagSource::File, Some(2)),
            ", disabled on this machine. Enable it in flags.json or TERMORCHARNESS_FLAGS, then restart termorcharness."
        );
        assert_eq!(pool_flag_tail(FlagSource::File, None), pool_flag_tail(FlagSource::File, Some(2)));
    }

    const TASK: &str = "desk-1795940000000-aaaaaa";

    /// Fixture rendable : la page Budgets ouverte sur une tâche dont le budget est déjà lu,
    /// le harness annonçant `methods`.
    fn budgets_page(cx: &mut gpui_kit::TestAppContext, methods: &[&str]) -> (Entity<AgentsStore>, Entity<BudgetsPage>, gpui_kit::AnyWindowHandle) {
        use gpui_kit::{Bounds, WindowBounds, WindowOptions, size};
        use inser_agents::store::{HarnessLink, PoolSlot};
        let store = crate::test_support::fresh(cx);
        cx.update(|cx| {
            use inser_agents::harness::mock::{MockHarness, MockOptions};
            let flags = [("orchestration.pool".to_string(), true)].into_iter().collect();
            let mock = MockHarness::new(MockOptions { flags_file: Some(flags), ..MockOptions::instant() });
            inser_agents::harness::set_harness_client(cx, Some(inser_agents::harness::HarnessClient::new(mock)));
        });
        store.update(cx, |s, _| {
            s.link = HarnessLink::Ready;
            s.rpc_protocol = Some(4);
            s.harness_methods = Some(methods.iter().map(|m| m.to_string()).collect());
            let task = serde_json::from_value(serde_json::json!({"taskId":TASK,"repo":"/projet","engine":"claude","state":"idle"})).unwrap();
            s.tasks.insert(TASK.into(), task);
            s.budgets.insert(TASK.into(), PoolSlot { pool: Some(pool(Some(1_000), None)), ..Default::default() });
        });
        let (window, page) = cx.update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(960.0), px(1200.0)) })),
                ..Default::default()
            };
            let page = std::cell::RefCell::new(None);
            let (window, _) = gpui_kit::open_window(options, cx, |w, cx| {
                let view = cx.new(|cx| BudgetsPage::new(w, cx));
                *page.borrow_mut() = Some(view.clone());
                cx.new(|cx| gpui_kit::base::Root::new(view, w, cx))
            })
            .unwrap();
            (window, page.into_inner().expect("page"))
        });
        cx.run_until_parked();
        (store, page, window)
    }

    fn shown(cx: &mut gpui_kit::TestAppContext, window: gpui_kit::AnyWindowHandle, id: &'static str) -> bool {
        use gpui_kit::test::TestWindowExt as _;
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.try_find(id).is_some()
        }).unwrap()
    }

    fn budget_sets(cx: &mut gpui_kit::TestAppContext) -> usize {
        cx.update(|cx| inser_agents::harness::harness_client(cx).mock().cloned()).expect("mock").calls_to("harness_budget_set").len()
    }

    /// « AC-5.1 : `harness_budget_pool` seul : plafonds lisibles, rien à enregistrer, Entrée n'envoie rien »
    #[gpui_kit::test]
    fn ac_5_1_lecture_seule_sans_harness_budget_set(cx: &mut gpui_kit::TestAppContext) {
        let (store, page, window) = budgets_page(cx, &["harness_budget_pool", "harness_flags"]);
        assert!(shown(cx, window, "budget-read-only"));
        for id in ["budget-save", "budget-clear"] {
            assert!(!shown(cx, window, id), "{id}");
        }
        assert!(store.read_with(cx, |s, _| s.budget_readable() && !s.budget_editable()));
        page.update(cx, |p, cx| {
            p.tokens = CeilingDraft { on: true, text: "2 000".into() };
            p.submit(cx);
        });
        cx.run_until_parked();
        assert_eq!(budget_sets(cx), 0);

        // Panneau déjà ouvert : l'annonce de l'écriture le rend éditable au rendu suivant.
        store.update(cx, |s, cx| {
            s.harness_methods = Some(["harness_budget_pool", "harness_budget_set", "harness_flags"].into_iter().map(String::from).collect());
            cx.notify();
        });
        assert!(shown(cx, window, "budget-save") && shown(cx, window, "budget-clear"));
        assert!(!shown(cx, window, "budget-read-only"));

        // Puis le lien tombe : de nouveau rien à enregistrer, et rien ne part.
        store.update(cx, |s, cx| {
            s.link = inser_agents::store::HarnessLink::Lost { reason: "coupé".into(), attempts: None };
            cx.notify();
        });
        assert!(!shown(cx, window, "budget-save") && !shown(cx, window, "budget-clear"));
        assert!(shown(cx, window, "budget-read-only"));
        page.update(cx, |p, cx| p.submit(cx));
        cx.run_until_parked();
        assert_eq!(budget_sets(cx), 0);
    }
}
