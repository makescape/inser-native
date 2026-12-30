//! US30 · T153 : « Comparer des moteurs » depuis la nouvelle session. Sélection de deux à
//! quatre couples moteur et modèle, récapitulatif (compte, consigne entière, pièces, révision,
//! changements non inclus, limites et refus), confirmation unique, puis le groupe : état de
//! chaque essai, relecture, reprise d'un seul essai et ouverture dans les volets.
//!
//! La consigne et les pièces sont relues dans le brouillon du volet, jamais modifiées ni vidées.
//! L'entrée n'apparaît que si un hôte de comparaison est en service ([`offered`]) : sur l'hôte
//! réel, sans garantie de base, aucun parcours existant ne change. La fixture du coordinateur
//! s'installe par [`install_fixture`].


use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, WeakEntity, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::defaults::{needs_instance, offered_engines, ready_instances_of};
use inser_agents::harness::mock::mock_repos;
use inser_agents::harness::{AttachmentInput, Isolation, PermissionMode, fresh_task_id};
use inser_agents::new_session::comparison::host::{DOUBLE_TRIGGER, DoubleHost, double_installed, install_double};
use inser_agents::new_session::comparison::{
    AttemptState, ComparisonGroup, ComparisonRequest, MAX_VARIANTS, MIN_VARIANTS, Preparation, StartRefusal, VariantChoice,
    short_revision,
};
use inser_agents::review::missions::proofs::ComparisonProofs;
use inser_agents::store::{AgentsStore, DraftSlot, catalog_key};
use inser_agents_ui::theme::ThreadTheme;
use inser_agents_ui::thread::composer::subchip;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::{Lucide, focus_ring, focus_ring_bordered, focus_ring_on_fill_bordered};
use inser_ui::typography::{self, Typography as _};

use super::QuickStart;
pub(super) use inser_agents::store::comparison_refusal;

/// Un couple proposé : moteur, modèle et compte affichés.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub choice: VariantChoice,
    pub label: String,
    pub account: String,
}

/// Les couples proposés : un par modèle connu de chaque moteur proposé, sinon le moteur seul.
/// Le compte affiché est celui qui sera transmis. Un moteur refusé par l'organisation n'y est pas.
pub fn candidates(s: &AgentsStore) -> Vec<Candidate> {
    let mut out = Vec::new();
    for engine in offered_engines(&s.engines) {
        let instances = s.providers.instances.as_deref();
        let mut targets = Vec::new();
        if engine.is_api() {
            for i in ready_instances_of(&engine.id, instances) {
                targets.push((Some(i.id.clone()), None, i.label.clone().unwrap_or_else(|| i.id.clone())));
            }
        }
        if targets.is_empty() && needs_instance(Some(engine), instances) == Some(false) {
            if let Some(listed) = s.account_on(&engine.id, None) {
                let name = listed.account.label.clone().filter(|l| !l.is_empty()).unwrap_or_else(|| listed.account.id.clone());
                targets.push((None, Some(listed.account.id.clone()), name));
            } else {
                targets.push((None, None, tr("Default account", "Compte par défaut").into()));
            }
        }
        for (instance, account, shown) in targets {
            if s.engine_lock(&engine.id, instance.as_deref().or(account.as_deref())).is_some() {
                continue;
            }
            let key = catalog_key(&engine.id, instance.as_deref());
            let models = s.models.get(&key).map(Vec::as_slice).unwrap_or_default();
            let base = VariantChoice { engine: engine.id.clone(), instance, account, ..Default::default() };
            if models.is_empty() {
                out.push(Candidate { choice: base, label: engine.name.clone(), account: shown });
                continue;
            }
            for model in models {
                out.push(Candidate {
                    choice: VariantChoice { model: Some(model.id.clone()), ..base.clone() },
                    label: format!("{} · {}", engine.name, model.name),
                    account: shown.clone(),
                });
            }
        }
    }
    out
}

/// L'entrée est proposée : un hôte de comparaison qui garantit la base est en service.
pub fn offered(cx: &mut App) -> bool {
    double_installed(cx) || AgentsStore::try_global(cx).is_some_and(|s| {
        inser_agents::new_session::comparison::host::local_offered(s.read(cx), cx)
    })
}

/// Fixture du coordinateur (harness simulé, `INSER_COMPARISON_DOUBLE=fixture`, application
/// compilée avec `--features automation`) : les projets simulés, figés sur leur révision,
/// `C:/Projets/inser` ayant un fichier non inclus.
pub fn install_fixture(cx: &mut App) -> Result<(), String> {
    let trigger = std::env::var(DOUBLE_TRIGGER).ok();
    install_double(cx, fixture_double(), trigger.as_deref())
}

pub(crate) fn fixture_double() -> DoubleHost {
    let double = DoubleHost::new("/synthetic/inser-comparison");
    for repo in mock_repos() {
        let dirty: &[&str] = if repo.name == "inser" { &["notes-locales.txt"] } else { &[] };
        double.add_repo(&repo.path, &repo.base, Some("main"), dirty);
    }
    double
}

pub struct ComparisonSheet {
    owner: WeakEntity<QuickStart>,
    profile: String,
    project: Option<String>,
    history: Option<Vec<(String, String)>>,
    slot: DraftSlot,
    store: Entity<AgentsStore>,
    mode: PermissionMode,
    chosen: Vec<VariantChoice>,
    /// Le récapitulatif montré ; toute modification de la sélection l'efface.
    preparation: Option<Preparation>,
    preparing: bool,
    starting: bool,
    notice: Option<String>,
    group: Option<String>,
    _observe: Subscription,
}

impl ComparisonSheet {
    fn new(owner: WeakEntity<QuickStart>, slot: DraftSlot, mode: PermissionMode, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let profile = store.read(cx).draft_profile();
        let project = store.read(cx).draft_project(slot).cloned();
        Self { owner, profile, project, history: None, slot, store, mode, chosen: Vec::new(), preparation: None, preparing: false, starting: false, notice: None, group: None, _observe: observe }
    }

    /// La demande d'après le brouillon actuel : jamais modifié par ce panneau.
    pub(super) fn current(&self, mode: Option<PermissionMode>, cx: &App) -> bool {
        let store = self.store.read(cx);
        Some(self.mode) == mode && store.draft_profile() == self.profile && store.draft_project(self.slot) == self.project.as_ref()
    }

    pub(super) fn consulting(&self) -> bool {
        self.group.is_some() || self.history.is_some()
    }

    fn busy(&self) -> bool {
        self.preparing || self.starting
    }

    fn close(&self, cx: &mut App) {
        let _ = self.owner.update(cx, |parent, cx| {
            parent.comparison = None;
            cx.notify();
        });
    }

    fn show_history(&mut self, cx: &mut Context<Self>) {
        if self.busy() { return; }
        self.notice = None;
        if self.history.take().is_none() {
            let store = self.store.read(cx);
            let mut rows = Vec::new();
            match store.comparison_history(cx) {
                Err(e) => self.notice = Some(e),
                Ok(ids) => for id in ids.into_iter().rev() {
                    match store.comparison_group(&id, cx) {
                        Ok(g) if Some(&g.base.repo) == self.project.as_ref() => {
                            let excerpt = g.consigne.split_whitespace().collect::<Vec<_>>().join(" ");
                            let summary = excerpt.chars().take(48).collect::<String>();
                            let count = g.variants.len();
                            let sha = short_revision(&g.base.revision);
                            let label = tr_format!("{summary} · {count} trials · {sha}", "{summary} · {count} essais · {sha}");
                            rows.push((id, label));
                        }
                        Ok(_) => {}
                        Err(e) => self.notice = Some(e),
                    }
                },
            }
            self.history = Some(rows);
        }
        cx.notify();
    }

    fn select_group(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.busy() || !self.current(Some(self.mode), cx) { return; }
        match self.store.read(cx).comparison_group(id, cx) {
            Ok(g) if Some(&g.base.repo) == self.project.as_ref() => {
                self.group = Some(g.group_id);
                self.history = None;
                self.notice = None;
                self.preparation = None;
                self.reopen(cx);
            }
            Ok(_) => self.notice = Some(tr("Project changed.", "Le projet a changé.").into()),
            Err(e) => self.notice = Some(e),
        }
        cx.notify();
    }

    fn request(&self, cx: &mut App) -> ComparisonRequest {
        let draft = DraftsStore::global(cx).read(cx).draft(self.slot.key());
        ComparisonRequest {
            repo: self.store.read(cx).draft_project(self.slot).cloned(),
            consigne: draft.text,
            pieces: draft.files.iter().map(|f| AttachmentInput { name: f.name.clone(), content: f.content.clone() }).collect(),
            variants: self.chosen.clone(),
            mode: self.mode,
        }
    }

    pub fn toggle(&mut self, choice: VariantChoice, cx: &mut Context<Self>) {
        if self.busy() || self.group.is_some() { return; }
        if let Some(at) = self.chosen.iter().position(|c| *c == choice) {
            self.chosen.remove(at);
        } else {
            self.chosen.push(choice);
        }
        self.preparation = None;
        self.notice = None;
        cx.notify();
    }

    pub fn prepare(&mut self, cx: &mut Context<Self>) {
        if self.busy() || self.group.is_some() {
            return;
        }
        if let Some(reason) = comparison_refusal(self.slot, cx) {
            self.preparation = None;
            self.notice = Some(reason.into());
            cx.notify();
            return;
        }
        self.preparing = true;
        self.preparation = None;
        self.notice = None;
        let request = self.request(cx);
        let decision = fresh_task_id();
        let task = self.store.update(cx, |s, cx| s.prepare_comparison(request, &decision, cx));
        cx.spawn(async move |this, cx| {
            let prep = task.await;
            let _ = this.update(cx, |this, cx| {
                this.preparing = false;
                this.preparation = Some(prep);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Confirmation unique : un second appui pendant le départ est sans effet, et le store
    /// retrouve de toute façon le même groupe pour la même décision.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self.preparation.clone().filter(|p| p.ready()) else { return };
        if self.busy() || self.group.is_some() {
            return;
        }
        if let Some(reason) = comparison_refusal(self.slot, cx) {
            self.preparation = None;
            self.notice = Some(reason.into());
            cx.notify();
            return;
        }
        self.starting = true;
        let request = self.request(cx);
        let task = self.store.update(cx, |s, cx| s.start_draft_comparison(shown, request, Some(self.slot), cx));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.starting = false;
                match result {
                    Ok(group) => {
                        this.group = Some(group.group_id);
                        this.notice = None;
                    }
                    Err(refusal) => {
                        // Conditions changées : le récapitulatif doit être refait et relu.
                        if matches!(refusal, StartRefusal::Diverged(_)) {
                            this.preparation = None;
                        }
                        this.notice = Some(refusal.text());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn follow(&mut self, task: gpui_kit::Task<Result<ComparisonGroup, String>>, cx: &mut Context<Self>) {
        self.starting = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.starting = false;
                this.notice = result.err();
                cx.notify();
            });
        })
        .detach();
    }

    pub fn retry(&mut self, variant: usize, cx: &mut Context<Self>) {
        if self.busy() { return; }
        let Some(id) = self.group.clone() else { return };
        let task = self.store.update(cx, |s, cx| s.retry_comparison(&id, variant, cx));
        self.follow(task, cx);
    }

    pub fn reopen(&mut self, cx: &mut Context<Self>) {
        if self.busy() { return; }
        let Some(id) = self.group.clone() else { return };
        let task = self.store.update(cx, |s, cx| s.reopen_comparison(&id, cx));
        self.follow(task, cx);
    }

    pub fn open_panes(&mut self, cx: &mut Context<Self>) {
        if self.busy() { return; }
        let Some(id) = self.group.clone() else { return };
        let opened = self.store.update(cx, |s, cx| s.open_comparison(&id, cx));
        if opened > 0 {
            self.close(cx);
        } else {
            self.notice = Some(tr("No trial has started yet.", "Aucun essai n’a encore démarré.").into());
            cx.notify();
        }
    }

    /// US31 : « Comparer les preuves » du groupe affiché, courant ou rouvert. La relecture ne
    /// fait que lire l'hôte ; sur la fixture du coordinateur seulement, des preuves simulées
    /// localement complètent ensuite les versions lues (jamais une preuve existante).
    pub fn evidence(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.group.clone() else { return };
        let proofs = ComparisonProofs::global(cx);
        let read = proofs.update(cx, |p, cx| {
            p.show(Some(id.clone()), cx);
            p.refresh(&id, cx)
        });
        let fixture = double_installed(cx);
        cx.spawn(async move |_, cx| {
            if read.await.is_ok() && fixture {
                let _ = proofs.update(cx, |p, cx| p.simulate_fixture(&id, cx));
            }
        })
        .detach();
    }

    /// Le groupe affiché, pour la fixture et les tests.
    pub fn group_id(&self) -> Option<&str> {
        self.group.as_deref()
    }
}

fn button(id: impl Into<gpui_kit::ElementId>, label: SharedString, enabled: bool, primary: bool, cx: &App) -> Button {
    let t = *cx.tokens();
    Button::new(id)
        .accessibility_label(label.clone())
        .focus_visible(move |d| d.shadow(if primary && enabled { focus_ring_on_fill_bordered(t.accent, t.on_accent) } else { vec![focus_ring_bordered(t.accent)] }))
        .rounded(px(6.0))
        .px(px(10.0))
        .py(px(4.0))
        .border_1()
        .border_color(if primary { t.accent } else { t.hairline })
        .when(primary && enabled, |d| d.bg(t.accent).text_color(t.on_accent))
        .when(!enabled, |d| d.opacity(0.5))
        .when(enabled, |d| d.cursor_pointer().hover(move |d| d.bg(t.chrome_hover).text_color(t.fg)))
        .child(label)
}

fn line(id: impl Into<gpui_kit::ElementId>, text: String, color: gpui_kit::Rgba) -> AnyElement {
    div().id(id).test_support().role(gpui_kit::Role::Label).aria_label(text.clone()).text_color(color).child(text).into_any_element()
}

impl Render for ComparisonSheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let this = cx.entity();
        let title: SharedString = tr("Compare engines", "Comparer des moteurs").into();
        let mut body: Vec<AnyElement> = Vec::new();
        let group = self.group.as_ref().map(|id| self.store.read(cx).comparison_group(id, cx));
        let enabled = !self.busy();
        if self.group.is_none() && self.project.is_some() {
            let toggle = this.clone();
            let label = if self.history.is_some() { tr("Back to selection", "Retour au choix") } else { tr("Previous comparisons", "Comparaisons précédentes") };
            body.push(button("comparison-history", label.into(), enabled, false, cx)
                .on_click(move |_, _, cx| toggle.update(cx, |s, cx| s.show_history(cx))).into_any_element());
        }
        if let Some(saved) = &self.history {
            if saved.is_empty() && self.notice.is_none() {
                body.push(line("comparison-empty", tr("No comparison for this project.", "Aucune comparaison pour ce projet.").into(), t.fg_muted));
            }
            let mut list = div().id("comparison-saved-list").max_h(px(320.0)).overflow_y_scroll();
            for (index, (id, label)) in saved.iter().enumerate() {
                let item = this.clone();
                let id = id.clone();
                list = list.child(button(("comparison-saved", index), label.clone().into(), enabled, false, cx)
                    .on_click(move |_, _, cx| item.update(cx, |s, cx| s.select_group(&id, cx))));
            }
            body.push(list.into_any_element());
        } else if let Some(Err(error)) = group {
            body.push(line("comparison-unavailable", error, t.diag_warning));
        } else if let Some(Ok(group)) = group {
            body.push(line("comparison-original", group.consigne.clone(), t.fg));
            body.push(line("comparison-mode", tr_format!("Permissions · {}", "Autorisations · {}", group.mode.label()), t.fg_soft));
            body.push(line(
                "comparison-group-base",
                tr_format!(
                    "Every trial starts from {} ({}).",
                    "Chaque essai part de {} ({}).",
                    short_revision(&group.base.revision),
                    group.base.branch.clone().unwrap_or_else(|| tr("detached HEAD", "HEAD détachée").into())
                ),
                t.fg_soft,
            ));
            for (i, variant) in group.variants.iter().enumerate() {
                let current = variant.current();
                let mut text = format!("{} · {}", variant.label, current.state.label());
                if current.previous.is_some() {
                    text.push_str(&tr_format!(" · attempt {}", " · tentative {}", variant.attempts.len()));
                }
                let reason = current.reason.clone();
                let retry = current.state.retryable();
                let this = this.clone();
                body.push(
                    div()
                        .id(("comparison-trial", i))
                        .test_support()
                        .role(gpui_kit::Role::Group)
                        .aria_label(text.clone())
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .py(px(4.0))
                        .border_b_1()
                        .border_color(t.hairline)
                        .child(div().flex().items_center().gap(px(8.0)).child(div().flex_1().min_w_0().text_color(t.fg).child(text)).when(retry, |d| {
                            d.child(
                                button(("comparison-retry", i), tr("Retry this trial", "Relancer cet essai").into(), enabled, false, cx)
                                    .on_click(move |_, _, cx| this.update(cx, |s, cx| s.retry(i, cx))),
                            )
                        }))
                        .when_some(reason, |d, r| d.child(line(("comparison-reason", i), r, if current.state == AttemptState::Started { t.fg_muted } else { t.diag_warning })))
                        .into_any_element(),
                );
            }
            let (reopen, open, evidence) = (this.clone(), this.clone(), this.clone());
            body.push(
                div()
                    .flex()
                    .gap(px(8.0))
                    .justify_end()
                    .child(button("comparison-reopen", tr("Check again", "Vérifier à nouveau").into(), enabled, false, cx).on_click(move |_, _, cx| reopen.update(cx, |s, cx| s.reopen(cx))))
                    .child(button("comparison-evidence", tr("Compare evidence", "Comparer les preuves").into(), enabled, false, cx).on_click(move |_, _, cx| evidence.update(cx, |s, cx| s.evidence(cx))))
                    .child(button("comparison-open", tr("Open in panes", "Ouvrir dans les volets").into(), enabled, true, cx).on_click(move |_, _, cx| open.update(cx, |s, cx| s.open_panes(cx))))
                    .into_any_element(),
            );
        } else {
            let offered = candidates(self.store.read(cx));
            body.push(line(
                "comparison-choose",
                tr_format!(
                    "Choose {MIN_VARIANTS} to {MAX_VARIANTS} engine and model pairs. Each trial gets its own worktree.",
                    "Choisis de {MIN_VARIANTS} à {MAX_VARIANTS} couples moteur et modèle. Chaque essai a son propre worktree."
                ),
                t.fg_soft,
            ));
            let mut options = div().id("comparison-options").max_h(px(210.0)).overflow_y_scroll();
            for (i, c) in offered.into_iter().enumerate() {
                let selected = self.chosen.contains(&c.choice);
                let label: SharedString = tr_format!("{} · account {}", "{} · compte {}", c.label, c.account).into();
                let this = this.clone();
                let choice = c.choice.clone();
                options = options.child(
                    Button::new(("comparison-variant", i))
                        .accessibility_label(label.clone())
                        .aria_selected(selected)
                        .focus_visible(move |d| d.shadow(vec![focus_ring(t.accent)]))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .rounded(px(6.0))
                        .px(px(8.0))
                        .py(px(4.0))
                        .cursor_pointer()
                        .when(selected, |d| d.bg(t.chrome_hover).text_color(t.fg))
                        .hover(move |d| d.bg(t.chrome_hover))
                        .child(Icon::new(if selected { Lucide::Check } else { Lucide::Circle }).with_size(px(14.0)))
                        .child(div().min_w_0().child(label))
                        .on_click(move |_, _, cx| this.update(cx, |s, cx| s.toggle(choice.clone(), cx)))
                        .into_any_element(),
                );
            }
            body.push(options.into_any_element());
            let can_prepare = enabled && !self.chosen.is_empty();
            let prepare = this.clone();
            body.push(
                div()
                    .flex()
                    .justify_end()
                    .child(
                        button("comparison-prepare", if self.preparing { tr("Preparing…", "Préparation…") } else { tr("Prepare the start", "Préparer le départ") }.into(), can_prepare, false, cx)
                            .when(can_prepare, |b| b.on_click(move |_, _, cx| prepare.update(cx, |s, cx| s.prepare(cx)))),
                    )
                    .into_any_element(),
            );
            if let Some(prep) = &self.preparation {
                body.extend(recap(prep, &self.request(cx), cx));
                let n = prep.variants.len();
                let ready = prep.ready() && enabled;
                let start = this.clone();
                let label: SharedString = if self.starting { tr("Starting trials…", "Démarrage des essais…").into() } else { tr_format!("Start {n} trials", "Lancer {n} essais").into() };
                body.push(
                    div()
                        .flex()
                        .justify_end()
                        .child(button("comparison-start", label, ready, true, cx).when(ready, |b| b.on_click(move |_, _, cx| start.update(cx, |s, cx| s.start(cx)))))
                        .into_any_element(),
                );
            }
        }
        if let Some(notice) = self.notice.clone() {
            body.push(
                div().id("comparison-notice").test_support().role(gpui_kit::Role::Status).aria_label(notice.clone()).text_color(t.diag_warning).child(notice).into_any_element(),
            );
        }
        div()
            .id("comparison-sheet")
            .test_support()
            .role(gpui_kit::Role::Group)
            .aria_label(title.clone())
            .flex()
            .flex_col()
            .gap(px(6.0))
            .mb(px(8.0))
            .p(px(10.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(t.hairline)
            .bg(t.panel)
            .text_role(typography::BODY, cx)
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().id("comparison-title").test_support().role(gpui_kit::Role::Heading).aria_label(title.clone()).flex_1().text_role(typography::ROW_TITLE, cx).text_color(t.fg).child(title))
                    .child(button("comparison-close", tr("Close", "Fermer").into(), true, false, cx).on_click(move |_, _, cx| this.update(cx, |s, cx| s.close(cx)))),
            )
            .children(body)
    }
}

/// Le récapitulatif : base, changements non inclus, consigne entière, pièces, variantes,
/// limites et refus. Rien n'est coupé.
fn recap(prep: &Preparation, request: &ComparisonRequest, cx: &App) -> Vec<AnyElement> {
    let t = *cx.tokens();
    let mut out = Vec::new();
    if let Some(base) = &prep.base {
        out.push(line(
            "comparison-base",
            tr_format!(
                "Base: commit {} on {}.",
                "Base : commit {} sur {}.",
                short_revision(&base.revision),
                base.branch.clone().unwrap_or_else(|| tr("detached HEAD", "HEAD détachée").into())
            ),
            t.fg,
        ));
        let excluded = if base.excluded.is_empty() {
            tr("No uncommitted change.", "Aucun changement non validé.").to_string()
        } else {
            tr_format!(
                "Not included in the copies: {}.",
                "Non inclus dans les copies : {}.",
                base.excluded.join(", ")
            )
        };
        out.push(line("comparison-excluded", excluded, if base.excluded.is_empty() { t.fg_muted } else { t.diag_warning }));
    }
    out.push(line(
        "comparison-consigne-size",
        tr_format!("Instruction ({} bytes), sent unchanged to each trial:", "Consigne ({} octets), envoyée telle quelle à chaque essai :", prep.consigne_bytes),
        t.fg_soft,
    ));
    out.push(
        div()
            .id("comparison-consigne")
            .test_support()
            .role(gpui_kit::Role::Label)
            .aria_label(request.consigne.clone())
            .max_h(px(160.0))
            .overflow_y_scroll()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(4.0))
            .bg(t.chrome_hover)
            .text_color(t.fg)
            .child(request.consigne.clone())
            .into_any_element(),
    );
    out.push(line("comparison-mode", tr_format!("Permissions · {}", "Autorisations · {}", prep.mode.label()), t.fg_soft));
    let pieces = if prep.pieces.is_empty() {
        tr("No attachment.", "Aucune pièce jointe.").to_string()
    } else {
        tr_format!("Attachments: {}.", "Pièces jointes : {}.", prep.pieces.join(", "))
    };
    out.push(line("comparison-pieces", pieces, t.fg_soft));
    for (i, v) in prep.variants.iter().enumerate() {
        let isolation = match v.isolation {
            Some(Isolation::Kernel) => tr("isolated", "isolé"),
            _ => tr("not isolated", "non isolé"),
        };
        out.push(line(("comparison-recap-variant", i), format!("{}. {} · {isolation}", i + 1, v.label), t.fg));
    }
    out.push(line(
        "comparison-limits",
        tr_format!(
            "Limits: {MIN_VARIANTS} to {MAX_VARIANTS} trials, one worktree each, opened in the free panes. Each trial uses its own engine quota.",
            "Limites : {MIN_VARIANTS} à {MAX_VARIANTS} essais, un worktree chacun, ouverts dans les volets libres. Chaque essai consomme le quota de son moteur."
        ),
        t.fg_muted,
    ));
    for (i, b) in prep.blockers.iter().enumerate() {
        out.push(
            div()
                .id(("comparison-blocker", i))
                .test_support()
                .role(gpui_kit::Role::Alert)
                .aria_label(b.text())
                .text_color(t.diag_warning)
                .child(b.text())
                .into_any_element(),
        );
    }
    out
}

impl QuickStart {
    /// La puce « Comparer des moteurs » ; ouvre le panneau sur ce brouillon.
    pub(super) fn comparison_chip(&self, th: &ThreadTheme, cx: &mut Context<Self>) -> AnyElement {
        let label = tr("Compare engines", "Comparer des moteurs");
        let open = self.comparison.is_some();
        let hover = th.accent;
        subchip("quick-start-compare", th)
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(label)
            .aria_expanded(open)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .child(Icon::new(Lucide::Layers).with_size(th.rem(0.875)))
            .child(label)
            .on_click(cx.listener(|q, _, _, cx| q.toggle_comparison(cx)))
            .into_any_element()
    }

    fn toggle_comparison(&mut self, cx: &mut Context<Self>) {
        if self.comparison.take().is_none() && !self.has_folder_selection(cx) && comparison_refusal(self.slot, cx).is_none() {
            let choice = self.choice(cx);
            let Some(mode) = self.resolution(&choice, cx).mode else { return };
            let slot = self.slot;
            let owner = cx.entity().downgrade();
            self.comparison = Some(cx.new(|cx| ComparisonSheet::new(owner, slot, mode, cx)));
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
