//! Navigation vers le fil SSH de la fenêtre principale. La demande ne contient
//! ni destination ni texte et ne possède aucun canal.
use gpui_kit::{AnyWindowHandle, App, Entity, EntityId, Focusable, Global, Subscription, Window};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::compose::excerpts::digest;
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::store::{AgentsStore, DraftSlot, View};

struct DraftTarget {
    slot: DraftSlot,
    generation: u64,
    project: Option<String>,
}

struct Request {
    window: AnyWindowHandle,
    store: EntityId,
    epoch: u64,
    profile: String,
    draft: Option<DraftTarget>,
    shown: bool,
    _watch: Subscription,
}

impl Global for Request {}

pub fn available(cx: &App) -> bool {
    AgentsStore::is_real_harness(cx) && cx.try_global::<inser_ui::core::CoreHandle>().is_some()
        && AgentsStore::try_global(cx).is_some_and(|s| !s.read(cx).switching_harness())
}

impl Request {
    fn current(&self, store: &Entity<AgentsStore>, cx: &App) -> bool {
        let s = store.read(cx);
        self.store == store.entity_id() && self.epoch == s.epoch && self.profile == s.draft_profile()
            && available(cx)
            && self.draft.as_ref().is_none_or(|d| s.draft_slot(s.active_pane()) == Some(d.slot)
                && s.draft_project(d.slot).map(|p| digest(p)) == d.project)
            && (s.view == View::Settings && s.settings_page == SettingsPage::Named(NamedPage::Harness)
                || self.shown && s.view == View::Sessions)
    }
}

/// Rejoindre la section de l'application sans modifier le projet ou le brouillon.
pub fn open(window: &Window, cx: &mut App) {
    if !available(cx) { return; }
    let store = AgentsStore::global(cx);
    let s = store.read(cx);
    let slot = s.draft_slot(s.active_pane()).filter(|_| s.view == View::Sessions);
    let draft = slot.map(|slot| DraftTarget {
        slot, generation: DraftsStore::global(cx).read(cx).draft_generation(slot.key()),
        project: store.read(cx).draft_project(slot).map(|p| digest(p)),
    });
    let watch = cx.observe(&store, |store, cx| {
        if cx.try_global::<Request>().is_some_and(|r| r.store == store.entity_id() && !r.current(&store, cx)) {
            cx.remove_global::<Request>();
        }
    });
    cx.set_global(Request {
        window: window.window_handle(), store: store.entity_id(),
        epoch: store.read(cx).epoch, profile: store.read(cx).draft_profile(), _watch: watch,
        draft, shown: false,
    });
    store.update(cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Harness)), cx));
}

/// Seule la section de la fenêtre demandeuse peut consommer cette ouverture.
pub fn take_request(window: &Window, cx: &mut App) -> bool {
    if cx.try_global::<Request>().is_none_or(|r| r.shown || r.window != window.window_handle()) {
        return false;
    }
    let mut request = cx.remove_global::<Request>();
    let current = AgentsStore::try_global(cx).is_some_and(|s| request.current(&s, cx));
    if current && request.draft.is_some() {
        request.shown = true;
        cx.set_global(request);
    }
    current
}

/// Au retour, le champ n'est présent dans l'arbre de focus qu'après son premier rendu.
/// Une autre commande ou un clic dans un contrôle visible garde la priorité.
pub fn resume_draft(slot: DraftSlot, input: &impl Focusable, window: &Window, cx: &mut App) {
    let Some(request) = cx.try_global::<Request>() else { return };
    if !request.shown || request.window != window.window_handle()
        || request.draft.as_ref().is_none_or(|d| d.slot != slot)
        || AgentsStore::try_global(cx).is_none_or(|s| s.read(cx).view != View::Sessions) {
        return;
    }
    let request = cx.remove_global::<Request>();
    let input = input.focus_handle(cx);
    window.defer(cx, move |w, cx| {
        let Some(draft) = &request.draft else { return };
        let Some(store) = AgentsStore::try_global(cx) else { return };
        if cx.has_global::<Request>() || cx.active_window().is_some_and(|id| id != request.window)
            || !request.current(&store, cx) || store.read(cx).view != View::Sessions
            || DraftsStore::global(cx).read(cx).draft_generation(slot.key()) != draft.generation {
            return;
        }
        crate::widgets::modal_focus::give_back(&input, w, cx);
    });
}
