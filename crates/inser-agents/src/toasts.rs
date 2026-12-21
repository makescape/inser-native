//! Notifications du mode Agents (port de `toasts.ts`, AC-1.6) : une pile de trois au plus, en
//! bas à droite, chacune avec son ton, sa durée et au plus une action. Logique pure (pousser,
//! retirer, mettre en pause, expirer) ; le store [`ToastsStore`] n'y ajoute qu'une minuterie pour
//! toute la pile.
//!
//! Hors d'une vue : [`toast`] affiche une notification, [`activate_toast`] lance son action.

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global, Task};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tone {
    Info,
    Success,
    Warning,
    Error,
}

/// Le bouton d'une notification : la lancer la ferme.
#[derive(Clone)]
pub struct ToastAction {
    pub label: String,
    pub run: Rc<dyn Fn(&mut App)>,
}

impl ToastAction {
    pub fn new(label: impl Into<String>, run: impl Fn(&mut App) + 'static) -> Self {
        Self { label: label.into(), run: Rc::new(run) }
    }
}

impl std::fmt::Debug for ToastAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToastAction").field("label", &self.label).finish()
    }
}

impl PartialEq for ToastAction {
    fn eq(&self, other: &Self) -> bool {
        self.label == other.label && Rc::ptr_eq(&self.run, &other.run)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToastOptions {
    pub action: Option<ToastAction>,
    /// Durée en ms ; `Some(0)` : reste jusqu'à sa fermeture (ou son remplacement).
    pub duration: Option<i64>,
}

impl ToastOptions {
    pub fn action(action: ToastAction) -> Self {
        Self { action: Some(action), duration: None }
    }
    pub fn duration(ms: i64) -> Self {
        Self { action: None, duration: Some(ms) }
    }
}

/// Horloge d'une notification : sans fin, en pause (temps restant), ou en marche (échéance).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clock {
    Sticky,
    Paused { remaining: i64 },
    Running { until: i64 },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Toast {
    pub id: u64,
    pub text: String,
    pub tone: Tone,
    pub action: Option<ToastAction>,
    pub clock: Clock,
}

/// La pile, la plus ancienne d'abord ; `paused` : survolée ou focalisée.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToastStack {
    pub items: Vec<Toast>,
    pub paused: bool,
    pub next: u64,
}

/// Notifications affichées à la fois : une de plus chasse la plus ancienne.
pub const TOAST_LIMIT: usize = 3;

fn base(tone: Tone) -> i64 {
    match tone {
        Tone::Info | Tone::Success => 4000,
        Tone::Warning => 6000,
        Tone::Error => 8000,
    }
}
/// Le temps de lire et d'atteindre une action.
const WITH_ACTION: i64 = 6000;
/// Au retour du pointeur ou du focus ailleurs, au moins ce temps reste.
const RESUME: i64 = 1000;

pub fn empty_stack() -> ToastStack {
    ToastStack::default()
}

/// Info et succès 4 s, avertissement 6 s, erreur 8 s ; 6 s au moins avec une action ; `0` : sans fin.
pub fn toast_duration(tone: Tone, options: &ToastOptions) -> i64 {
    let chosen = options.duration.unwrap_or_else(|| base(tone));
    if chosen == 0 || options.action.is_none() { chosen } else { chosen.max(WITH_ACTION) }
}

fn clock_of(duration: i64, paused: bool, now: i64) -> Clock {
    if duration == 0 {
        Clock::Sticky
    } else if paused {
        Clock::Paused { remaining: duration }
    } else {
        Clock::Running { until: now + duration }
    }
}

/// Ajoute une notification en fin de pile : la même (texte et ton) est remplacée, la plus
/// ancienne part au-delà de trois.
pub fn push_toast(stack: &ToastStack, text: &str, tone: Tone, options: &ToastOptions, now: i64) -> ToastStack {
    let id = stack.next + 1;
    let toast = Toast {
        id,
        text: text.to_string(),
        tone,
        action: options.action.clone(),
        clock: clock_of(toast_duration(tone, options), stack.paused, now),
    };
    let mut items: Vec<Toast> = stack.items.iter().filter(|t| t.text != text || t.tone != tone).cloned().collect();
    items.push(toast);
    let skip = items.len().saturating_sub(TOAST_LIMIT);
    ToastStack { items: items.split_off(skip), paused: stack.paused, next: id }
}

pub fn remove_toast(stack: &ToastStack, id: u64) -> ToastStack {
    ToastStack { items: stack.items.iter().filter(|t| t.id != id).cloned().collect(), ..stack.clone() }
}

/// Survol ou focus de la pile : chaque horloge s'arrête, puis repart d'où elle en était (1 s au moins).
pub fn pause_toasts(stack: &ToastStack, paused: bool, now: i64) -> ToastStack {
    if stack.paused == paused {
        return stack.clone();
    }
    let items = stack
        .items
        .iter()
        .map(|t| {
            let clock = match t.clock {
                Clock::Running { until } if paused => Clock::Paused { remaining: (until - now).max(0) },
                Clock::Paused { remaining } if !paused => Clock::Running { until: now + remaining.max(RESUME) },
                c => c,
            };
            Toast { clock, ..t.clone() }
        })
        .collect();
    ToastStack { items, paused, next: stack.next }
}

/// Retire les notifications échues à `now`.
pub fn expire_toasts(stack: &ToastStack, now: i64) -> ToastStack {
    let items = stack.items.iter().filter(|t| !matches!(t.clock, Clock::Running { until } if until <= now)).cloned().collect();
    ToastStack { items, ..stack.clone() }
}

/// La prochaine échéance de la pile ; `None` : aucune horloge en marche.
pub fn next_deadline(stack: &ToastStack) -> Option<i64> {
    stack
        .items
        .iter()
        .filter_map(|t| match t.clock {
            Clock::Running { until } => Some(until),
            _ => None,
        })
        .min()
}

// ---------- store ----------

/// Événement du store des notifications : la pile a changé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToastsEvent {
    Changed,
}

/// `useToasts` : la pile affichée, et l'attention (survol, focus) qui met les horloges en pause.
pub struct ToastsStore {
    pub stack: ToastStack,
    pub hovered: bool,
    pub focused: bool,
    /// Une seule minuterie pour toute la pile, même pendant une rafale de remplacements.
    timer: Option<Task<()>>,
}

impl EventEmitter<ToastsEvent> for ToastsStore {}

struct ToastsGlobal(Entity<ToastsStore>);
impl Global for ToastsGlobal {}

impl Default for ToastsStore {
    fn default() -> Self {
        Self { stack: empty_stack(), hovered: false, focused: false, timer: None }
    }
}

impl ToastsStore {
    /// L'entité globale, créée à la première demande.
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<ToastsGlobal>() {
            return g.0.clone();
        }
        let entity = cx.new(|_| Self::default());
        cx.set_global(ToastsGlobal(entity.clone()));
        entity
    }

    /// Les notifications affichées, la plus ancienne d'abord.
    pub fn items(&self) -> &[Toast] {
        &self.stack.items
    }

    fn apply(&mut self, change: impl FnOnce(&ToastStack) -> ToastStack, cx: &mut Context<Self>) {
        let next = change(&self.stack);
        if next != self.stack {
            self.stack = next;
            cx.emit(ToastsEvent::Changed);
            cx.notify();
        }
        self.schedule(cx);
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        self.timer = None;
        let Some(at) = next_deadline(&self.stack) else { return };
        let delay = Duration::from_millis((at - crate::now_ms()).max(0) as u64);
        self.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |s, cx| s.apply(|stack| expire_toasts(stack, crate::now_ms().max(at)), cx));
        }));
    }

    /// Affiche une notification ; rend son id.
    pub fn show(&mut self, text: &str, tone: Tone, options: ToastOptions, cx: &mut Context<Self>) -> u64 {
        let now = crate::now_ms();
        self.apply(|s| push_toast(s, text, tone, &options, now), cx);
        self.stack.next
    }

    pub fn dismiss(&mut self, id: u64, cx: &mut Context<Self>) {
        self.apply(|s| remove_toast(s, id), cx);
    }

    /// Ferme la notification et rend son action, à lancer ensuite (voir [`activate_toast`]).
    pub fn take_action(&mut self, id: u64, cx: &mut Context<Self>) -> Option<ToastAction> {
        let action = self.stack.items.iter().find(|t| t.id == id).and_then(|t| t.action.clone());
        self.dismiss(id, cx);
        action
    }

    /// Le pointeur ou le focus entre dans la pile ou en sort (`None` : inchangé).
    pub fn set_attention(&mut self, hovered: Option<bool>, focused: Option<bool>, cx: &mut Context<Self>) {
        self.hovered = hovered.unwrap_or(self.hovered);
        self.focused = focused.unwrap_or(self.focused);
        let paused = self.hovered || self.focused;
        let now = crate::now_ms();
        self.apply(|s| pause_toasts(s, paused, now), cx);
    }

    /// Vide la pile (tests) ; les ids continuent.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.apply(|s| ToastStack { items: vec![], paused: false, next: s.next }, cx);
    }
}

/// Affiche une notification hors d'une vue (store du mode Agents) ; rend son id.
pub fn toast(cx: &mut App, text: impl Into<String>, tone: Tone, options: ToastOptions) -> u64 {
    let text = text.into();
    ToastsStore::global(cx).update(cx, |s, cx| s.show(&text, tone, options, cx))
}

/// Lance l'action d'une notification, qui se ferme d'abord.
pub fn activate_toast(cx: &mut App, id: u64) {
    let action = ToastsStore::global(cx).update(cx, |s, cx| s.take_action(id, cx));
    if let Some(action) = action {
        (action.run)(cx);
    }
}

/// Pose le store global.
pub fn init(cx: &mut App) {
    ToastsStore::global(cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

    const NOW: i64 = 1_000_000;

    fn action() -> ToastAction {
        ToastAction::new("Relancer", |_| {})
    }

    fn none() -> ToastOptions {
        ToastOptions::default()
    }

    // « durées : info et succès 4 s, avertissement 6 s, erreur 8 s ; 6 s au moins avec une action ; 0 sans fin »
    #[test]
    fn durations() {
        assert_eq!(toast_duration(Tone::Info, &none()), 4000);
        assert_eq!(toast_duration(Tone::Success, &none()), 4000);
        assert_eq!(toast_duration(Tone::Warning, &none()), 6000);
        assert_eq!(toast_duration(Tone::Error, &none()), 8000);
        assert_eq!(toast_duration(Tone::Info, &ToastOptions::action(action())), 6000);
        assert_eq!(toast_duration(Tone::Error, &ToastOptions::action(action())), 8000);
        assert_eq!(toast_duration(Tone::Info, &ToastOptions { action: Some(action()), duration: Some(0) }), 0);
        assert_eq!(toast_duration(Tone::Info, &ToastOptions::duration(2000)), 2000);
    }

    // « pile : trois au plus, la plus ancienne chassée ; la même notification est remplacée, pas doublée »
    #[test]
    fn stack_limit_and_replace() {
        let mut s = empty_stack();
        for text in ["a", "b", "c", "d"] {
            s = push_toast(&s, text, Tone::Info, &none(), NOW);
        }
        assert_eq!(s.items.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(), ["b", "c", "d"]);
        s = push_toast(&s, "b", Tone::Info, &none(), NOW + 10);
        assert_eq!(s.items.iter().map(|t| (t.text.as_str(), t.id)).collect::<Vec<_>>(), [("c", 3), ("d", 4), ("b", 5)]);
        s = push_toast(&s, "b", Tone::Error, &none(), NOW);
        assert_eq!(
            s.items.iter().map(|t| format!("{}:{:?}", t.text, t.tone)).collect::<Vec<_>>(),
            ["d:Info", "b:Info", "b:Error"]
        );
        assert_eq!(remove_toast(&s, 5).items.iter().map(|t| t.id).collect::<Vec<_>>(), [4, 6]);
        assert_eq!(remove_toast(&s, 99), s);
    }

    // « échéances : chacune selon son ton, une notification sans fin reste »
    #[test]
    fn deadlines() {
        let mut s = push_toast(&empty_stack(), "info", Tone::Info, &none(), NOW);
        s = push_toast(&s, "erreur", Tone::Error, &none(), NOW);
        s = push_toast(&s, "collante", Tone::Warning, &ToastOptions::duration(0), NOW);
        assert_eq!(next_deadline(&s), Some(NOW + 4000));
        assert_eq!(expire_toasts(&s, NOW + 3999), s);
        s = expire_toasts(&s, NOW + 4000);
        assert_eq!(s.items.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(), ["erreur", "collante"]);
        s = expire_toasts(&s, NOW + 60_000);
        assert_eq!(s.items.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(), ["collante"]);
        assert_eq!(next_deadline(&s), None);
    }

    // « survol ou focus : les horloges s'arrêtent, puis repartent d'où elles en étaient (1 s au moins) »
    #[test]
    fn pause_and_resume() {
        let mut s = push_toast(&empty_stack(), "a", Tone::Info, &none(), NOW);
        s = push_toast(&s, "b", Tone::Error, &none(), NOW);
        s = pause_toasts(&s, true, NOW + 3500);
        assert_eq!(next_deadline(&s), None);
        assert_eq!(expire_toasts(&s, NOW + 60_000), s);
        s = push_toast(&s, "c", Tone::Info, &none(), NOW + 3600);
        assert_eq!(s.items[2].clock, Clock::Paused { remaining: 4000 });
        s = pause_toasts(&s, false, NOW + 10_000);
        assert_eq!(
            s.items.iter().map(|t| t.clock).collect::<Vec<_>>(),
            [
                Clock::Running { until: NOW + 11_000 },
                Clock::Running { until: NOW + 14_500 },
                Clock::Running { until: NOW + 14_000 }
            ]
        );
        assert_eq!(pause_toasts(&s, false, NOW), s);
    }

    // « store : une action ferme sa notification puis s'exécute »
    #[gpui_kit::test]
    fn store_action_closes_then_runs(cx: &mut TestAppContext) {
        let ran = Rc::new(std::cell::Cell::new(0));
        let r = ran.clone();
        let id = cx.update(|cx| {
            toast(cx, "termorcharness s'est arrêté", Tone::Error, ToastOptions::action(ToastAction::new("Relancer", move |_| r.set(r.get() + 1))))
        });
        let store = cx.update(ToastsStore::global);
        assert_eq!(store.read_with(cx, |s, _| s.items().iter().map(|t| t.id).collect::<Vec<_>>()), [id]);
        cx.update(|cx| activate_toast(cx, id));
        assert_eq!(ran.get(), 1);
        assert!(store.read_with(cx, |s, _| s.items().is_empty()));
    }
}
