//! US18 · T089 · La pile de la PR active dans la fiche de session, sur demande.
//!
//! Fermée par défaut : une seule ligne compacte (« Afficher la pile »), aucun formulaire et
//! aucune lecture tant qu'elle n'est pas ouverte. Ouverte, elle se pose dans une surface centrée
//! sur la fenêtre ([`surface`]) : l'état daté, les couches de la branche de base à la dernière
//! (base, numéro, lien confirmé ou déduit, état, PR active), la cause d'un blocage dite une
//! fois, les liens incertains mis à part, puis l'unique étape proposée. L'aperçu d'un
//! changement de base, d'une revalidation ou d'une PR enfant prend la place de la liste, avec
//! sa seule confirmation. La fusion reste « Fusionner sur GitHub » (US17), seulement signalée
//! ici. Les textes de la forge sont des données. Ce qui se lit est décrit dans [`sheet`].
//!
//! Chaque clic appartient à une étape de la carte : un clic conservé par une autre fenêtre ou
//! un ancien rendu est ignoré. Une action lance au plus une opération puis une lecture ; rien
//! n'est relu en boucle et le reste de la fiche n'est pas rechargé.
//!
//! La fiche ouvre la pile à la demande. La fusion vérifie sa propre lecture de la pile
//! avant aperçu et avant envoi. Voir `docs/piles-pr.md`.

use std::rc::Rc;
use std::sync::Arc;

use futures::future::LocalBoxFuture;
use inser_agents::review::pr_stack::{self as desk_ops, OpStage, SharedDesk, StackJournal, next_step};
use inser_core::session_panel::forge::ForgeKind;
use inser_core::session_panel::pr_ci::Verdict;
use inser_core::session_panel::pr_link::{ActiveLink, PrSnapshot};
use inser_core::session_panel::pr_stack::{
    self as protocol, Layer, LayerState, Link, OpKind, OpPreview, OpResult, Provenance, ReceiptKind, StackBlock, StackForge,
    StackProjection, StackScope, Step,
};

use super::*;

mod sheet;
mod surface;

pub use sheet::{
    LayerCells, LinkMark, StackLine, StackRole, StackSlot, StackTone, StateMark, layer_cells, layer_label, stack_lines, summary_label,
    uncertain_label,
};
pub use surface::{OnStackAction, render_stack_entry, render_stack_lines, render_stack_surface, surface_frame};

/// Ce qu'une ligne active déclenche.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackUiAction {
    /// Ouvre la pile et la lit si besoin.
    Open,
    Close,
    Reread,
    /// Aperçu de l'étape proposée.
    Preview,
    /// Confirme l'aperçu montré.
    Confirm,
    /// Abandonne l'aperçu ; rien n'est envoyé.
    Cancel,
    /// Accepte la nouvelle base déclarée d'une couche dont la parenté a changé.
    Acknowledge,
    /// Relit une issue incertaine.
    Verify,
}

/// L'état montré d'une pile.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StackView {
    pub open: bool,
    pub busy: bool,
    pub projection: Option<StackProjection>,
    /// Refus de la dernière action ou lecture.
    pub failure: Vec<StackBlock>,
    pub preview: Option<OpPreview>,
    pub result: Option<OpResult>,
    /// Une issue à vérifier et son motif.
    pub pending: Option<String>,
    /// Reçus gardés pour cette pile.
    pub receipts: usize,
    /// Avertissement du journal.
    pub note: Option<String>,
    /// La PR liée a changé depuis la lecture.
    pub stale: bool,
}

/// États rendables pour les captures du coordinateur (double strict, aucune commande).
#[doc(hidden)]
pub fn stack_fixture_views(now_ms: i64) -> Vec<(&'static str, StackView)> {
    use inser_core::session_panel::pr_stack::double::StackDouble;
    use inser_core::session_panel::pr_stack::{StackInputs, StackOutcome, project};
    let pr = |n| inser_core::session_panel::pr_link::PrRef::github("acme", "app", n).expect("ref");
    let scope = |n| StackScope::new(&pr(n), "synth-user", "profil-demo").expect("portée");
    let read = |forge: &StackDouble, n| match futures::executor::block_on(forge.read(&scope(n), now_ms)) {
        StackOutcome::Read(r) => Some(r),
        _ => None,
    };
    let empty = protocol::Baseline::new();
    let none = StackInputs { squashed: &[], baseline: &empty, revalidated: &[] };
    let mut out = vec![("ferme", StackView::default())];
    let forge = StackDouble::three("acme", "app", "synth-user", [1, 2, 3]);
    let Some(reading) = read(&forge, 3) else { return out };
    let blocked = project(&reading, none);
    out.push(("a-rouge", StackView { open: true, projection: Some(blocked.clone()), ..Default::default() }));
    out.push(("ferme-resume", StackView { open: false, projection: Some(blocked.clone()), ..Default::default() }));
    // Longue pile (défilement du corps) : la dernière couche répétée, numéros et branches distincts.
    let mut long = blocked;
    if let Some(last) = long.chain.last().cloned() {
        for n in 4..=14 {
            let mut layer = last.clone();
            layer.obs.pr = pr(n);
            layer.obs.base_ref = long.chain.last().map(|l| l.obs.head_ref.clone()).unwrap_or_default();
            layer.obs.head_ref = format!("stack/etape-{n}");
            long.chain.push(layer);
        }
    }
    out.push(("longue", StackView { open: true, projection: Some(long), receipts: 2, ..Default::default() }));
    let receipt = forge.with(|w| w.squash_merge(1, now_ms));
    let squashed: Vec<_> = receipt.into_iter().collect();
    let inputs = StackInputs { squashed: &squashed, baseline: &empty, revalidated: &[] };
    if let Some(reading) = read(&forge, 3) {
        let projection = project(&reading, inputs);
        let step = Step::Retarget { pr: pr(2), to_base_ref: "main".into() };
        if let Ok(preview) = futures::executor::block_on(protocol::prepare(&forge, &scope(3), &step, inputs, now_ms)) {
            out.push(("reecriture", StackView { open: true, projection: Some(projection), preview: Some(preview), ..Default::default() }));
        }
    }
    let looped = StackDouble::three("acme", "app", "synth-user", [1, 2, 3]);
    looped.with(|w| w.prs[0].base_ref = "stack/c".into());
    if let Some(reading) = read(&looped, 3) {
        out.push(("boucle", StackView { open: true, projection: Some(project(&reading, none)), receipts: 1, ..Default::default() }));
    }
    out.push((
        "a-verifier",
        StackView { open: true, pending: Some(tr("GitHub did not answer. Read the stack again.", "GitHub n’a pas répondu. Relis la pile.").into()), ..Default::default() },
    ));
    out
}

// ---------- carte ----------

/// La même vue peut rouvrir la même PR à la même étape. La génération de la
/// liaison distingue alors les anciens clics et les réponses encore en vol.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct StackKey {
    entity: gpui_kit::EntityId,
    serial: u64,
    pr: String,
}

/// La lecture de la pile et celle de la fiche sont distinctes. Un push, un changement
/// de cible ou un changement de dépôt entre les deux interdit l’action.
fn linked_version(p: &StackProjection, link: &PrSnapshot) -> bool {
    let Some(layer) = p.layer(&link.pr) else { return false };
    let obs = &layer.obs;
    let state = match obs.state {
        LayerState::Open => "open",
        LayerState::Closed => "closed",
        LayerState::Merged { .. } => "merged",
    };
    let same = |a: &Option<String>, b: &Option<String>| match (a, b) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        (None, None) => true,
        _ => false,
    };
    p.scope.pr.same(&link.pr)
        && p.account.eq_ignore_ascii_case(&link.account)
        && link.state.eq_ignore_ascii_case(state)
        && obs.draft == link.is_draft
        && obs.head_ref == link.head_ref
        && obs.head_sha == link.head_sha
        && same(&obs.head_owner, &link.head_owner)
        && same(&obs.head_repo, &link.head_repo)
        && obs.base_ref == link.base_ref
        && link.base_sha.as_ref().is_none_or(|sha| *sha == obs.base_sha)
}

fn same_link(a: &PrSnapshot, b: &PrSnapshot) -> bool {
    a.pr.same(&b.pr)
        && a.account == b.account
        && a.state == b.state
        && a.is_draft == b.is_draft
        && a.head_ref == b.head_ref
        && a.head_sha == b.head_sha
        && a.head_owner == b.head_owner
        && a.head_repo == b.head_repo
        && a.base_ref == b.base_ref
        && a.base_sha == b.base_sha
}

struct StackCard {
    step: u64,
    scope: StackScope,
    link: PrSnapshot,
    forge: Arc<dyn StackForge>,
    view: StackView,
}

struct ProfileDesk {
    desk: SharedDesk,
    journal: StackJournal,
    warning: Option<String>,
}

/// Les cartes ouvertes et les pupitres par profil (partagés entre fenêtres).
#[derive(Default)]
pub(crate) struct StackCards {
    cards: std::collections::HashMap<StackKey, StackCard>,
    desks: std::collections::HashMap<String, ProfileDesk>,
    /// La surface de chaque fiche : ses lignes du rendu, son clavier.
    surfaces: std::collections::HashMap<gpui_kit::EntityId, surface::SurfaceState>,
    /// Tests : transport imposé.
    #[cfg(test)]
    pub(crate) forge: Option<Arc<dyn StackForge>>,
}

impl gpui_kit::Global for StackCards {}

/// La vue peut changer de carte sans que la fenêtre disparaisse. Les pupitres du
/// profil et les cartes des autres fenêtres restent en place.
pub(super) fn release_stack(entity: gpui_kit::EntityId, cx: &mut App) {
    if cx.has_global::<StackCards>() {
        let cards = cx.default_global::<StackCards>();
        cards.cards.retain(|k, _| k.entity != entity);
        cards.surfaces.remove(&entity);
    }
}

pub(super) fn track_stack_window(cx: &mut Context<SessionPanelView>) {
    let entity = cx.entity_id();
    cx.on_release(move |_, cx| release_stack(entity, cx)).detach();
}

/// Ce qu'une action lance.
enum Job {
    Read,
    Verify,
    Preview(Step),
    Confirm(String),
}

#[derive(Default)]
struct JobOutcome {
    preview: Option<Result<OpPreview, Vec<StackBlock>>>,
    result: Option<OpResult>,
    observed: Option<Result<desk_ops::Observed, Vec<StackBlock>>>,
    pending: Option<String>,
    receipts: usize,
    note: Option<String>,
}

fn pending_reason(desk: &SharedDesk, scope: &StackScope) -> Option<String> {
    desk.read(|d| match d.intent(scope).map(|i| &i.stage) {
        Some(OpStage::Settled(OpResult::ToVerify { reason })) => Some(reason.clone()),
        Some(OpStage::Sending) => Some(tr("A stack operation is being sent", "Une opération de pile est en cours d’envoi").into()),
        _ => None,
    })
}

/// Le runtime de `Core` en production ; l'exécuteur de GPUI sans `Core` (tests sur doubles).
fn spawn_job<T: Send + 'static>(cx: &App, job: impl std::future::Future<Output = T> + Send + 'static) -> LocalBoxFuture<'static, T> {
    if cx.has_global::<CoreHandle>() {
        Box::pin(inser_ui::core::run(cx, move |_| job))
    } else {
        Box::pin(cx.background_executor().spawn(job))
    }
}

impl SessionPanelView {
    fn stack_desk(&self, profile: &str, cx: &mut Context<Self>) -> (SharedDesk, StackJournal, Option<String>) {
        let storage = inser_agents::persist::storage(cx);
        let now = inser_agents::now_ms();
        let cards = cx.default_global::<StackCards>();
        let entry = cards.desks.entry(profile.to_string()).or_insert_with(|| {
            let journal = StackJournal::new(storage, profile);
            let (desk, warning) = journal.load(now);
            ProfileDesk { desk: SharedDesk::new(desk), journal, warning }
        });
        (entry.desk.clone(), entry.journal.clone(), entry.warning.clone())
    }

    fn stack_forge(&self, active: &ActiveLink, account: &str, cx: &mut Context<Self>) -> Arc<dyn StackForge> {
        #[cfg(test)]
        if let Some(forge) = cx.default_global::<StackCards>().forge.clone() {
            return forge;
        }
        protocol::stack_forge_for(&active.pr, account, super::pr_link::forge_tools(cx).unwrap_or_default())
    }

    fn stack_scope(&self, active: &ActiveLink, cx: &App) -> Option<StackScope> {
        let snapshot = active.snapshot.as_ref().filter(|s| active.fresh && s.pr.same(&active.pr))?;
        StackScope::new(&active.pr, &snapshot.account, &self.store.read(cx).draft_profile()).ok()
    }

    /// Synchronise la carte de `active` et rend ses lignes ; `None` : rien à montrer.
    pub(crate) fn pr_stack_lines(&mut self, index: usize, active: &ActiveLink, cx: &mut Context<Self>) -> Option<(StackKey, u64, Vec<StackLine>)> {
        let serial = self.link_serial;
        let entity = cx.entity_id();
        if !self.link_current(serial, cx) {
            cx.default_global::<StackCards>().cards.retain(|k, _| k.entity != entity);
            return None;
        }
        let scope = self.stack_scope(active, cx)?;
        let link = active.snapshot.as_ref()?;
        let key = StackKey { entity, serial, pr: active.pr.key() };
        let (desk, _, warning) = self.stack_desk(&scope.profile, cx);
        let cards = &mut cx.default_global::<StackCards>().cards;
        cards.retain(|k, _| k.entity != entity || k.serial == serial);
        let reset = cards.get(&key).is_none_or(|c| c.scope != scope);
        if reset {
            let forge = self.stack_forge(active, &scope.account, cx);
            let view = StackView {
                note: warning,
                pending: pending_reason(&desk, &scope),
                receipts: desk.read(|d| d.receipts_for(&scope).count()),
                ..Default::default()
            };
            cx.default_global::<StackCards>().cards.insert(key.clone(), StackCard { step: 0, scope: scope.clone(), link: link.clone(), forge, view });
        }
        let card = cx.default_global::<StackCards>().cards.get_mut(&key)?;
        // La PR liée a changé : l'aperçu montré ne vaut plus, rien n'est relu sans demande.
        if !same_link(&card.link, link) {
            card.view.busy = false;
            card.link = link.clone();
            card.step += 1;
            if card.view.preview.take().is_some() {
                desk.update(|d| d.dismiss(&scope));
            }
            card.view.stale = card.view.projection.is_some();
        }
        let lines = stack_lines(index, &card.view, inser_agents::now_ms());
        Some((key, card.step, lines))
    }

    /// Après la fusion d'une couche, la pile reste à montrer si d'autres PR en dépendent ou si une
    /// de ses opérations attend son issue.
    pub(super) fn stack_remains(&self, active: &ActiveLink, cx: &mut Context<Self>) -> bool {
        let Some(scope) = self.stack_scope(active, cx) else { return false };
        let (desk, _, _) = self.stack_desk(&scope.profile, cx);
        pending_reason(&desk, &scope).is_some() || desk.read(|d| d.baseline(&scope).is_some_and(|known| known.len() > 1))
    }

    /// La couche liée peut avoir une dépendance déjà connue. Le contrôle distant reste
    /// obligatoire au moment de préparer puis d’envoyer, y compris si la pile est repliée.
    pub(super) fn stack_stops_squash(&self, active: &ActiveLink, cx: &mut Context<Self>) -> bool {
        // Les piles ne sont lues que sur GitHub : sans elles, rien à attendre.
        if active.pr.kind() == ForgeKind::GitLab {
            return false;
        }
        let Some(scope) = self.stack_scope(active, cx) else { return true };
        let key = StackKey { entity: cx.entity_id(), serial: self.link_serial, pr: active.pr.key() };
        let cards = cx.default_global::<StackCards>();
        let Some(card) = cards.cards.get(&key).filter(|c| c.scope == scope) else {
            return false;
        };
        let view = &card.view;
        view.busy || view.stale || view.pending.is_some() || !view.failure.is_empty()
            || view.projection.as_ref().is_some_and(|p| protocol::squash_gate(p, &active.pr).is_err())
    }

    /// Ce qu'il faut à la fusion réelle (US17) pour son verrou aval :
    /// `inser_agents::review::pr_stack::squash_gate_fresh(desk.mutex(), &*forge, &scope, now)`.
    pub(crate) fn pr_stack_gate(&mut self, active: &ActiveLink, cx: &mut Context<Self>) -> Option<(SharedDesk, Arc<dyn StackForge>, StackScope)> {
        if !self.link_current(self.link_serial, cx) {
            return None;
        }
        let scope = self.stack_scope(active, cx)?;
        let key = StackKey { entity: cx.entity_id(), serial: self.link_serial, pr: active.pr.key() };
        let (desk, _, _) = self.stack_desk(&scope.profile, cx);
        let known = cx.default_global::<StackCards>().cards.get(&key)
            .filter(|c| c.scope == scope && active.snapshot.as_ref().is_some_and(|s| same_link(s, &c.link)))
            .map(|c| c.forge.clone());
        let forge = match known {
            Some(forge) => forge,
            None => self.stack_forge(active, &scope.account, cx),
        };
        Some((desk, forge, scope))
    }

    /// La carte conserve le transport, jamais le témoin d'une opération précédente.
    pub(super) fn stack_job<T, Fut>(
        &self, forge: Arc<dyn StackForge>, work: impl FnOnce(Arc<dyn StackForge>) -> Fut, cx: &mut Context<Self>,
    ) -> Option<gpui_kit::Task<T>>
    where
        T: Send + 'static,
        Fut: std::future::Future<Output = T> + Send + 'static,
    {
        let scope = self.store.read(cx).pr_head_read(&self.card.as_ref()?.task_id);
        Some(super::pr_link::observe_forge(cx, self.store.clone(), scope, |cx, observations| {
            spawn_job(cx, work(Arc::new(protocol::ObservedStack { inner: forge, observations })))
        }))
    }

    /// Une action de la carte `key` prise à l'étape `step`.
    pub(crate) fn pr_stack_action(&mut self, key: &StackKey, step: u64, action: StackUiAction, cx: &mut Context<Self>) {
        if key.entity != cx.entity_id() || !self.link_current(key.serial, cx) {
            return;
        }
        // Montrer ou refermer la surface pendant un échange ne touche ni à l'opération ni à
        // son étape : son issue sera appliquée, la surface n'est jamais une impasse.
        if matches!(action, StackUiAction::Open | StackUiAction::Close)
            && let Some(card) = cx.default_global::<StackCards>().cards.get_mut(key).filter(|c| c.step == step && c.view.busy)
        {
            card.view.open = action == StackUiAction::Open;
            if card.view.open {
                for (other, card) in cx.default_global::<StackCards>().cards.iter_mut() {
                    if other.entity == key.entity && other != key {
                        card.view.open = false;
                    }
                }
            }
            cx.notify();
            return;
        }
        let Some((scope, link, forge)) = cx
            .default_global::<StackCards>()
            .cards
            .get(key)
            .filter(|c| c.step == step && !c.view.busy)
            .map(|c| (c.scope.clone(), c.link.clone(), c.forge.clone()))
        else {
            return;
        };
        if !self.card.as_ref().is_some_and(|card| {
            card.link.resolution().active.iter().any(|a| {
                self.stack_scope(a, cx).as_ref() == Some(&scope) && a.snapshot.as_ref().is_some_and(|s| same_link(s, &link))
            })
        }) {
            return;
        }
        let (desk, journal, _) = self.stack_desk(&scope.profile, cx);
        if action == StackUiAction::Open {
            // Une seule surface par fiche : ouvrir une pile replie celle d'une autre PR.
            for (other, card) in cx.default_global::<StackCards>().cards.iter_mut() {
                if other.entity == key.entity && other != key {
                    card.view.open = false;
                }
            }
        }
        let Some(card) = cx.default_global::<StackCards>().cards.get_mut(key) else { return };
        let view = &mut card.view;
        let job = match action {
            StackUiAction::Open => {
                view.open = true;
                if view.projection.is_some() && !view.stale {
                    card.step += 1;
                    cx.notify();
                    return;
                }
                Job::Read
            }
            StackUiAction::Close => {
                view.open = false;
                card.step += 1;
                cx.notify();
                return;
            }
            StackUiAction::Cancel => {
                desk.update(|d| d.dismiss(&scope));
                view.preview = None;
                card.step += 1;
                cx.notify();
                return;
            }
            StackUiAction::Confirm => match view.preview.as_ref().filter(|p| p.confirmable() && !view.stale && view.pending.is_none()) {
                Some(preview) => Job::Confirm(preview.fingerprint.clone()),
                None => return,
            },
            StackUiAction::Preview => {
                let step = view.projection.as_ref().and_then(next_step).cloned();
                match step.filter(|s| matches!(s, Step::Retarget { .. } | Step::Revalidate { .. } | Step::CreateChild { .. })) {
                    Some(step) if view.preview.is_none() && view.pending.is_none() && !view.stale => Job::Preview(step),
                    _ => return,
                }
            }
            StackUiAction::Acknowledge => {
                let Some(projection) = view.projection.clone().filter(|_| !view.stale) else { return };
                let Some(Step::FixLink { pr }) = next_step(&projection).cloned() else { return };
                let accepted = desk.update(|d| d.acknowledge(&scope, &projection, &pr));
                match accepted {
                    Ok(()) => {
                        if let Err(why) = journal.save(&desk.read(|d| d.clone())) {
                            view.note = Some(why);
                        }
                        Job::Read
                    }
                    Err(block) => {
                        view.failure = vec![block];
                        card.step += 1;
                        cx.notify();
                        return;
                    }
                }
            }
            StackUiAction::Reread => Job::Read,
            StackUiAction::Verify if view.pending.is_some() => Job::Verify,
            StackUiAction::Verify => return,
        };
        view.busy = true;
        view.failure.clear();
        view.result = None;
        card.step += 1;
        let expected = card.step;
        let key = key.clone();
        let work = move |forge: Arc<dyn StackForge>| async move {
            let now = inser_agents::now_ms();
            let mut out = JobOutcome::default();
            let effect = match job {
                Job::Read => false,
                Job::Verify => {
                    out.result = desk_ops::reconcile(desk.mutex(), &*forge, &scope, now).await;
                    true
                }
                Job::Preview(step) => {
                    out.preview = Some(desk_ops::prepare(desk.mutex(), &*forge, &scope, &step, now).await);
                    false
                }
                Job::Confirm(fingerprint) => {
                    out.result = Some(desk_ops::confirm_recorded(desk.mutex(), &*forge, &scope, &fingerprint, now, &journal).await);
                    true
                }
            };
            if effect && let Err(why) = journal.save(&desk.read(|d| d.clone())) {
                out.note = Some(why);
            }
            // La chaîne est recalculée après chaque reçu ; un aperçu se lit avec sa pile.
            if !matches!(out.preview, Some(Err(_))) {
                out.observed = Some(desk_ops::read(desk.mutex(), &*forge, &scope, now).await);
            }
            out.pending = pending_reason(&desk, &scope);
            out.receipts = desk.read(|d| d.receipts_for(&scope).count());
            out
        };
        let Some(task) = self.stack_job(forge, work, cx) else { return };
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |view, cx| view.pr_stack_apply(&key, expected, outcome, cx));
        })
        .detach();
        cx.notify();
    }

    fn pr_stack_apply(&mut self, key: &StackKey, expected: u64, outcome: JobOutcome, cx: &mut Context<Self>) {
        let current = self.link_current(key.serial, cx);
        let Some(card) = cx.default_global::<StackCards>().cards.get_mut(key) else { return };
        // Une issue d'une autre étape, d'une autre liaison ou d'une fiche fermée est caduque.
        if !current || card.step != expected {
            return;
        }
        let view = &mut card.view;
        view.busy = false;
        card.step += 1;
        match outcome.preview {
            Some(Ok(preview)) => view.preview = Some(preview),
            Some(Err(blocks)) => view.failure = blocks,
            None => {}
        }
        if let Some(result) = outcome.result {
            view.preview = None;
            view.result = Some(result);
        }
        match outcome.observed {
            Some(Ok(observed)) => {
                if !observed.dropped.is_empty() {
                    view.preview = None;
                    view.failure.extend(observed.dropped);
                }
                view.stale = !linked_version(&observed.projection, &card.link);
                if view.stale {
                    view.preview = None;
                }
                view.projection = Some(observed.projection);
            }
            Some(Err(blocks)) => {
                view.stale = view.projection.is_some();
                view.preview = None;
                view.failure.extend(blocks);
            }
            None => {}
        }
        view.pending = outcome.pending;
        view.receipts = outcome.receipts;
        if outcome.note.is_some() {
            view.note = outcome.note;
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::{assert_stack_released, link_stack};
