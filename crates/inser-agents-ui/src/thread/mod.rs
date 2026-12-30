//! Le fil d'une session et son compositeur (`features/agents/thread/*.tsx`).
//!
//! Adapté du code source de T3 Code (MIT, © 2026 T3 Tools Inc.), projet non affilié.
//! Disposition de components/ChatView.tsx : le fil, et le compositeur posé par-dessus son pied.

// Compositeur et pièces réutilisées par QuickStart et les réglages.
pub mod attachments;
pub mod composer;
pub mod composition;
pub mod dictation;
pub mod context_chip;
pub mod excerpt_inbox;
pub mod find_bar;
pub mod goal_confirm;
pub mod mentions;
pub mod images;
pub mod model_picker;
pub mod queue_tray;
mod playback;
pub mod reading;
pub mod references;
pub mod trust_dock;
// Chronologie du fil.
pub mod changes_card;
pub mod parts;
pub mod pending_approval;
pub(crate) mod pending_question;
pub mod rows_view;
pub mod timeline;
pub mod view;

pub use composer::Composer;
pub use timeline::Timeline;
pub use view::ThreadView;

use gpui_kit::{AnyElement, App, Bounds, Pixels, ScrollHandle, Window, px};

/// Après le placement des enfants, les bornes tiennent déjà compte des
/// défilements imbriqués. Le décalage sera appliqué à l'image suivante.
fn reveal_y(scroll: &ScrollHandle, row: Bounds<Pixels>, window: &mut Window) {
    let area = scroll.bounds();
    let delta = if row.top() < area.top() || row.size.height > area.size.height {
        area.top() - row.top()
    } else {
        (area.bottom() - row.bottom()).min(px(0.))
    };
    if delta != px(0.) {
        let mut offset = scroll.offset();
        offset.y += delta;
        scroll.set_offset(offset);
        window.on_next_frame(|w, _| w.refresh());
    }
}

/// Au-dessus du champ : la confiance du projet (AC-3.6), puis la file d'attente.
pub(crate) fn dock_items(
    task_id: &str,
    selected: gpui_kit::Entity<Option<String>>,
    navigating: bool,
    tray: ScrollHandle,
    room: gpui_kit::Size<Pixels>,
    actions: queue_tray::ComposerActions,
    cx: &mut App,
) -> Vec<AnyElement> {
    use gpui_kit::IntoElement as _;
    let store = inser_agents::store::AgentsStore::global(cx);
    if store.read(cx).service_review().is_some() { return Vec::new() }
    let cards = inser_agents::derive::cards_of(store.read(cx).cards.values(), task_id);
    let mut items: Vec<AnyElement> = cards
        .into_iter()
        .filter(|c| c.kind == inser_agents::harness::RequestKind::Trust)
        .map(|c| trust_dock::TrustDock::new(c).into_any_element())
        .collect();
    items.push(queue_tray::QueueTray::new(task_id.to_string()).selection(selected, navigating, tray, room).composer_actions(actions).into_any_element());
    items
}

pub fn init(cx: &mut App) {
    composer::init(cx);
    timeline::init(cx);
}
