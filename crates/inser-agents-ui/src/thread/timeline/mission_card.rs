//! La révision de mission proposée, dans le fil du coordinateur (DEV-INS-8, AC-5.3) : ses nœuds,
//! dépendances, consignes, critères de fin, chemins, moteurs, tentatives maximales, réglages
//! (échéance, budget, limites), ce qu'elle invalide et ses différences avec la révision d'avant.
//! Approuver ou refuser passe par `Missions::decide` sur la vue montrée : une vue périmée n'envoie
//! rien et fait relire la mission, comme le tableau de l'onglet Mission. Un refus du harness est
//! montré tel quel (AC-5.8). Distincte de la carte de plan (US02) et des autorisations.
//!
//! Le fil lit la mission de sa session une fois par lien ([`ensure_read`]), seulement si
//! l'inventaire annonce les méthodes (sinon `read_board` la marque absente sans appel) et jamais
//! pour un travailleur. Logique et appels : `inser_agents::review::missions`.

use std::collections::HashMap;

use gpui_kit::base::Button;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, Global, InteractiveElement, IntoElement, ParentElement, Render, Role,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use inser_agents::review::missions::operator::{
    DecisionScope, MissionSnapshot, PermittedAction, action_label, mission_state_label, refusal_text,
};
use inser_agents::review::missions::{AlertRoute, Missions, MissionsEvent, ShownView};
use inser_agents::store::{AgentsStore, HarnessLink};
use inser_agents::thread::mission::revision::{NodeDef, node_change_text, node_changes, plain, setting_changes};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::{Lucide, focus_ring, focus_ring_on_fill};
use inser_ui::typography;

use super::{Item, Timeline};
use crate::theme::{ThreadTheme, ThreadTypography as _, alpha};

/// Ce que la carte montre ; un changement la remesure dans la liste du fil.
#[derive(Clone, Debug, PartialEq)]
pub struct MissionCardView {
    /// L'instantané lu, avec sa révision proposée.
    pub snapshot: MissionSnapshot,
    /// Les décisions sont envoyables (instantané relu sur ce lien, rien en vol).
    pub enabled: bool,
    pub acting: bool,
    /// Le dernier refus du harness, tel quel.
    pub refusal: Option<String>,
    /// Un refus local, sans appel (vue périmée, réponse perdue…).
    pub notice: Option<String>,
}

/// La carte de `task_id`, ou `None` sans révision proposée à montrer (pur).
pub fn mission_view(missions: &Missions, store: &AgentsStore, task_id: &str) -> Option<MissionCardView> {
    let board = missions.board(task_id).filter(|b| b.live())?;
    let snapshot = board.snapshot.clone().filter(|s| s.proposal.is_some())?;
    Some(MissionCardView {
        enabled: board.actions_enabled(store.epoch),
        acting: board.acting.is_some(),
        refusal: board.refusal.clone(),
        notice: board.notice.clone(),
        snapshot,
    })
}

/// La carte suit les demandes et la proposition de plan, et précède la carte des changements.
pub(super) fn with_mission(items: &mut Vec<Item>, view: Option<MissionCardView>) {
    let Some(view) = view else { return };
    let at = items.iter().rposition(|item| matches!(item, Item::Changes { .. })).unwrap_or(items.len());
    items.insert(at, Item::Mission(Box::new(view)));
}

/// Les sessions dont le fil a demandé la mission, avec l'époque du lien de cette demande.
#[derive(Default)]
struct ThreadReads(HashMap<String, u64>);
impl Global for ThreadReads {}

/// Lit la mission de `task_id` une fois par lien (époque), pour toutes les fenêtres : lien établi,
/// session connue, pas un travailleur. Rend `true` si une lecture est demandée. Les alertes
/// nouvelles vont au premier plan (pastille et toast, AC-5.9).
pub fn ensure_read(task_id: &str, cx: &mut App) -> bool {
    let store = AgentsStore::global(cx);
    let s = store.read(cx);
    if s.link != HarnessLink::Ready || !s.tasks.contains_key(task_id) || s.worker_session(task_id) {
        return false;
    }
    let epoch = s.epoch;
    let reads = cx.default_global::<ThreadReads>();
    if reads.0.get(task_id) == Some(&epoch) {
        return false;
    }
    reads.0.insert(task_id.to_string(), epoch);
    Missions::global(cx).update(cx, |m, cx| m.read_board(task_id, AlertRoute::Foreground, cx)).detach();
    true
}

/// Le fil se redessine quand la mission de sa session change.
pub(super) fn follow(cx: &mut Context<Timeline>) -> Subscription {
    let missions = Missions::global(cx);
    cx.subscribe(&missions, |this, _, MissionsEvent::Changed(id), cx| {
        if id == this.task_id.as_ref() {
            this.refresh(cx);
        }
    })
}

/// La carte d'une session, avec une vue propre à chaque fenêtre.
pub(super) fn mission_card(task_id: &SharedString, window: &mut Window, cx: &mut App) -> AnyElement {
    let key = ElementId::Name(format!("mission-card-{task_id}").into());
    let task = task_id.clone();
    window.use_keyed_state(key, cx, |_, cx| MissionCard::new(task, cx)).into_any_element()
}

pub(super) struct MissionCard {
    task_id: SharedString,
    store: Entity<AgentsStore>,
    missions: Entity<Missions>,
    _subs: Vec<Subscription>,
}

impl MissionCard {
    pub(super) fn new(task_id: SharedString, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let missions = Missions::global(cx);
        let subs = vec![cx.observe(&store, |_, _, cx| cx.notify()), cx.observe(&missions, |_, _, cx| cx.notify())];
        Self { task_id, store, missions, _subs: subs }
    }

    /// Approuver ou refuser la révision proposée, sur la vue montrée quand on a cliqué.
    fn decide(&mut self, action: PermittedAction, shown: ShownView, cx: &mut Context<Self>) {
        let task = self.task_id.to_string();
        self.missions.update(cx, |m, cx| m.decide(&task, DecisionScope::Proposal, action, &shown, cx)).detach();
    }
}

/// Une révision dite en douze caractères au plus (empreinte du Kernel, ou numéro).
pub fn short_revision(revision: &serde_json::Value) -> String {
    plain(revision).chars().take(12).collect()
}

/// « titre · après … · moteur · chemins … · n tentatives max ».
pub fn node_line(n: &NodeDef) -> String {
    let mut parts = vec![if n.title.is_empty() { n.id.clone() } else { n.title.clone() }];
    if !n.after.is_empty() {
        parts.push(tr_format!("after {}", "après {}", n.after.join(", ")));
    }
    if let Some(engine) = &n.engine {
        parts.push(match &n.model {
            Some(model) => format!("{engine} · {model}"),
            None => engine.clone(),
        });
    }
    match &n.touches {
        Some(paths) if paths.is_empty() => parts.push(tr("no paths", "aucun chemin").into()),
        Some(paths) => parts.push(tr_format!("paths {}", "chemins {}", paths.join(", "))),
        None => {}
    }
    if let Some(max) = n.max_attempts {
        parts.push(tr_format!("{max} attempts max", "{max} tentatives max"));
    }
    parts.join(" · ")
}

/// Ce que l'approbation invalide, selon le harness.
pub fn invalidates_text(invalidates: Option<&[String]>, title_of: impl Fn(&str) -> String) -> String {
    match invalidates {
        Some([]) => tr("Approving invalidates no node.", "L’approbation n’invalide aucun nœud.").to_string(),
        Some(list) => {
            let names = list.iter().map(|id| title_of(id)).collect::<Vec<_>>().join(", ");
            tr_format!("Approving invalidates: {names}", "L’approbation invalide : {names}")
        }
        None => tr("The harness did not say what this revision invalidates.", "Le harness n’indique pas ce que cette révision invalide.").to_string(),
    }
}

/// Une différence de réglage, lisible : « Budget : — → 5 $ · 400 000 jetons · 40 tours ». Les
/// réglages du Kernel (`kernel::SETTINGS`) sont nommés et mis en forme ; une clé inconnue garde son
/// nom et sa valeur brute (« aucune » si absente).
pub fn setting_line(name: &str, before: Option<&serde_json::Value>, after: Option<&serde_json::Value>) -> String {
    let Some(title) = setting_title(name) else {
        let none = || tr("none", "aucune").to_string();
        return format!("{} : {} → {}", name, before.map(plain).unwrap_or_else(none), after.map(plain).unwrap_or_else(none));
    };
    let (before, after) = (setting_value(name, before), setting_value(name, after));
    tr_format!("{title}: {before} → {after}", "{title} : {before} → {after}")
}

fn setting_title(name: &str) -> Option<&'static str> {
    Some(match name {
        "deadlineSecs" => tr("Deadline", "Échéance"),
        "budget" => tr("Budget", "Budget"),
        "limits" => tr("Limits", "Limites"),
        "note" => tr("Note", "Note"),
        "unattended" => tr("Unattended", "Sans surveillance"),
        "finalChecks" => tr("Final checks", "Vérifications finales"),
        _ => return None,
    })
}

/// La valeur d'un réglage connu ; absente ou vide : « — » ; type inattendu : valeur brute.
fn setting_value(name: &str, value: Option<&serde_json::Value>) -> String {
    use serde_json::Value;
    const EMPTY: &str = "—";
    let Some(value) = value else { return EMPTY.into() };
    let text = match (name, value) {
        (_, Value::Null) => String::new(),
        ("deadlineSecs", Value::Number(n)) => n.as_u64().map_or_else(|| n.to_string(), duration),
        ("unattended", Value::Bool(b)) => if *b { tr("yes", "oui") } else { tr("no", "non") }.into(),
        (_, Value::Array(items)) => items.iter().map(plain).collect::<Vec<_>>().join(", "),
        (_, Value::Object(map)) => map.iter().map(|(k, v)| quantity(k, v)).collect::<Vec<_>>().join(" · "),
        (_, other) => plain(other),
    };
    if text.trim().is_empty() { EMPTY.into() } else { text }
}

/// Une entrée de budget ou de limite : « 5 $ », « 400 000 jetons », « 8 nœuds max » ; sinon `clé: valeur`.
fn quantity(key: &str, value: &serde_json::Value) -> String {
    let count = value.as_u64();
    match (key, count) {
        ("tokens", Some(n)) => plural(n, ("token", "tokens"), ("jeton", "jetons")),
        ("turns", Some(n)) => plural(n, ("turn", "turns"), ("tour", "tours")),
        ("maxNodes", Some(n)) => {
            let n = plural(n, ("node", "nodes"), ("nœud", "nœuds"));
            tr_format!("{n} max", "{n} max")
        }
        ("costUsd", _) if value.is_number() => {
            let amount = value.as_f64().unwrap_or_default();
            let text = if amount.fract() == 0.0 { grouped(amount as u64) } else { format!("{amount:.2}") };
            match inser_core::i18n::current() {
                inser_core::i18n::Language::French => format!("{} $", text.replace('.', ",")),
                _ => format!("${text}"),
            }
        }
        _ => format!("{key}: {}", plain(value)),
    }
}

fn plural(n: u64, en: (&'static str, &'static str), fr: (&'static str, &'static str)) -> String {
    let (one, many) = (tr(en.0, fr.0), tr(en.1, fr.1));
    format!("{} {}", grouped(n), if n == 1 { one } else { many })
}

/// Les milliers groupés : « 400,000 » en anglais, « 400 000 » (espace fine insécable) en français.
pub(crate) fn grouped(n: u64) -> String {
    let sep = tr(",", "\u{202f}");
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push_str(sep);
        }
        out.push(c);
    }
    out
}

/// Une durée en secondes, dans sa plus grande unité exacte : jours, heures, minutes, secondes.
fn duration(secs: u64) -> String {
    match secs {
        s if s > 0 && s % 86_400 == 0 => plural(s / 86_400, ("day", "days"), ("jour", "jours")),
        s if s > 0 && s % 3_600 == 0 => plural(s / 3_600, ("hour", "hours"), ("heure", "heures")),
        s if s > 0 && s % 60 == 0 => plural(s / 60, ("minute", "minutes"), ("minute", "minutes")),
        s => plural(s, ("second", "seconds"), ("seconde", "secondes")),
    }
}

/// Un texte de la carte, lu tel quel par les lecteurs d'écran et les tests ; `indent` : sous son nœud.
fn label(id: impl Into<ElementId>, text: impl Into<SharedString>, color: impl Into<gpui_kit::Hsla>, indent: bool) -> impl IntoElement {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(text.clone())
        .min_w_0()
        .when(indent, |d| d.pl(px(10.0)))
        .text_color(color)
        .child(text)
        .test_support()
}

fn action(id: impl Into<ElementId>, label: impl Into<SharedString>, primary: bool, disabled: bool, th: ThreadTheme) -> Button {
    let label = label.into();
    Button::new(id)
        .accessibility_label(label.clone())
        .disabled(disabled)
        .flex_none()
        .h(th.rem(1.75))
        .px(px(10.0))
        .rounded(px(7.0))
        .th_role(typography::BUTTON_SM, &th)
        .text_color(if primary { th.primary_fg } else { th.foreground })
        .when(primary, |b| b.bg(th.primary))
        .when(!primary, |b| b.bg(th.secondary))
        .when(disabled, |b| b.opacity(0.5))
        .when(!disabled, |b| b.cursor_pointer())
        .focus_visible(move |s| s.shadow(if primary { focus_ring_on_fill(th.ring, th.primary_fg) } else { vec![focus_ring(th.ring)] }))
        .hover(move |s| if primary { s.bg(alpha(th.primary, 0.9)) } else { s.bg(th.accent) })
        .child(label)
}

impl Render for MissionCard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let Some(view) = mission_view(self.missions.read(cx), self.store.read(cx), &self.task_id) else {
            return div().into_any_element();
        };
        let snap = &view.snapshot;
        let Some(p) = snap.proposal.as_ref() else { return div().into_any_element() };
        let shown = ShownView::of(snap);
        let title_of = |id: &str| {
            p.nodes
                .iter()
                .find(|n| n.id == id)
                .map(|n| n.title.clone())
                .or_else(|| snap.nodes_before().iter().find(|n| n.id == id).map(|n| n.title.clone()))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| id.to_string())
        };
        let heading = tr_format!("Proposed mission revision {}", "Révision de mission proposée {}", short_revision(&p.revision));
        let state = tr_format!(
            "Current revision {} · {}",
            "Révision en cours {} · {}",
            short_revision(&snap.revision),
            mission_state_label(&snap.state)
        );
        let mut body = div().flex().flex_col().gap(px(4.0));
        for (i, n) in p.nodes.iter().enumerate() {
            body = body.child(label(("mission-card-node", i), node_line(n), th.foreground, false));
            if !n.prompt.is_empty() {
                body = body.child(label(("mission-card-prompt", i), n.prompt.clone(), th.muted_fg, true));
            }
            if let Some(done) = &n.done_when {
                body = body.child(label(("mission-card-done", i), tr_format!("Done when: {done}", "Fini quand : {done}"), th.muted_fg, true));
            }
        }
        let before: Vec<NodeDef> = snap.nodes_before().iter().map(|n| n.def()).collect();
        let changes = node_changes(&before, &p.nodes);
        let mut diff = div().flex().flex_col().gap(px(4.0)).pt(px(6.0)).border_t_1().border_color(th.border);
        if changes.is_empty() {
            diff = diff.child(label("mission-card-unchanged", tr("No node changes.", "Aucun nœud modifié."), th.muted_fg, false));
        }
        for (i, change) in changes.iter().enumerate() {
            diff = diff.child(label(("mission-card-change", i), node_change_text(change, title_of), th.foreground, false));
        }
        for (i, s) in setting_changes(snap.settings_before(), &p.settings).iter().enumerate() {
            let text = setting_line(&s.name, snap.settings_before().get(&s.name), p.settings.get(&s.name));
            diff = diff.child(label(("mission-card-setting", i), text, th.foreground, false));
        }
        diff = diff.child(label("mission-card-invalidates", invalidates_text(p.invalidates.as_deref(), title_of), th.warning, false));
        let mut buttons = div().flex().flex_wrap().items_center().justify_end().gap(px(6.0)).pt(px(8.0)).border_t_1().border_color(th.border);
        for (i, permitted) in p.actions.iter().enumerate() {
            let (permitted, shown) = (permitted.clone(), shown.clone());
            let primary = permitted.action == "approve";
            buttons = buttons.child(
                action(("mission-card-action", i), action_label(&permitted.action), primary, !view.enabled, th)
                    .on_click(cx.listener(move |this, _, _, cx| this.decide(permitted.clone(), shown.clone(), cx))),
            );
        }
        div()
            .id("mission-card")
            .role(Role::Group)
            .aria_label(heading.clone())
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .min_w_0()
            .mb(px(8.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(th.border)
            .bg(th.card)
            .p(px(12.0))
            .gap(px(8.0))
            .th_role(typography::META, &th)
            .text_color(th.muted_fg)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().flex_none().text_color(th.primary).child(Icon::new(Lucide::ListChecks).with_size(th.rem(0.875))))
                    .child(
                        div()
                            .id("mission-card-title")
                            .role(Role::Heading)
                            .aria_label(heading.clone())
                            .min_w_0()
                            .flex_1()
                            .text_color(th.foreground)
                            .child(heading)
                            .test_support(),
                    ),
            )
            .child(label("mission-card-state", state, th.muted_fg, false))
            .child(body)
            .child(diff)
            .when(view.acting, |d| d.child(label("mission-card-status", tr("Sending the decision…", "Envoi de la décision…"), th.foreground, false)))
            .when_some(view.notice.clone(), |d, text| d.child(label("mission-card-notice", text, th.warning, false)))
            .when_some(view.refusal.as_deref().map(refusal_text), |d, text| d.child(label("mission-card-refusal", text, th.error_fg, false)))
            .child(buttons)
            .test_support()
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
