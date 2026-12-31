//! Le fil d'une session (`thread/Thread.tsx`).
//!
//! Adapté du code source de T3 Code (MIT, © 2026 T3 Tools Inc.), projet non affilié.
//! La liste et le bloc de saisie se partagent la colonne. La hauteur de la file et du
//! compositeur réduit la zone de défilement dans la même frame, sans recouvrir les messages.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, container_query, div, px, relative,
};
use inser_agents::store::AgentsStore;
use inser_agents::thread::nav::{ThreadNav, ThreadNavEvent};
use inser_ui::typography::{self, Typography as _};

use super::find_bar::{FindBar, FindEvent, FindPosition};

use super::composer::Composer;
use super::timeline::{ReadingPosition, Timeline, lane_padding};
use crate::theme::ThreadTheme;

/// La carte de session suit le bord inférieur de la recherche quand elle apparaît ou disparaît.
pub struct FindVisibilityChanged;

impl EventEmitter<FindVisibilityChanged> for ThreadView {}

/// Une fenêtre recrée les vues liées à son clavier et à sa liste virtualisée.
/// Seuls les repères de lecture suivent le fil, sans les abonnements de la source.
pub struct ThreadPosition {
    reading: ReadingPosition,
    find: Option<FindPosition>,
    editing_find: bool,
}

pub struct ThreadView {
    task_id: SharedString,
    timeline: Entity<Timeline>,
    composer: Entity<Composer>,
    focus: FocusHandle,
    relay_tray: gpui_kit::ScrollHandle,
    dock_scroll: gpui_kit::ScrollHandle,
    dock_focus: FocusHandle,
    last_dock_focus: Option<gpui_kit::WeakFocusHandle>,
    revealed_size: Option<gpui_kit::Size<gpui_kit::Pixels>>,
    /// La recherche (Ctrl+F), ouverte.
    find: Option<Entity<FindBar>>,
    editing_find: bool,
    _subs: Vec<Subscription>,
}

impl ThreadView {
    /// Le fil de la session `task_id` ; lit le store (`AgentsStore::global`) et s'y abonne.
    pub fn new(task_id: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let task_id = task_id.into();
        let store = AgentsStore::global(cx);
        let composer = cx.new(|cx| Composer::new(task_id.clone(), window, cx));
        let timeline = cx.new(|cx| {
            let mut timeline = Timeline::new(task_id.clone(), window, cx);
            timeline.decision_return = Some(composer.focus_handle(cx));
            timeline
        });
        // Un fil qui s'ouvre sur le message qu'on vient d'envoyer (écran « nouvelle session ») :
        // le clavier suit, Échap arrête ce tour et Entrée écrit la suite.
        if store.read(cx).echoes.contains_key(task_id.as_ref()) {
            let view = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                let _ = view.update(cx, |t, cx| t.resume_input(window, cx));
            });
        }
        let nav = ThreadNav::global(cx);
        let quotes = super::references::QuoteDesk::global(cx);
        let subs = vec![
            cx.subscribe(&composer, |_, _, _: &super::composer::RelayVisibilityChanged, cx| cx.notify()),
            cx.observe(&quotes, |_, _, cx| cx.notify()),
            cx.observe(&composer.read(cx).queue_selected.clone(), |_, _, cx| cx.notify()),
            cx.observe(&store, |this, _, cx| {
                this.sync(cx);
                cx.notify();
            }),
            cx.subscribe_in(&nav, window, |this, _, ev: &ThreadNavEvent, window, cx| {
                if let ThreadNavEvent::Find(req) = ev
                    && req.task_id == this.task_id.as_ref()
                {
                    this.open_find(window, cx);
                } else if let ThreadNavEvent::Compose { task_id, from } = ev
                    && task_id == this.task_id.as_ref()
                    && from.is_focused(window)
                    && this.composer.focus_handle(cx).is_rendered(window)
                {
                    this.composer.update(cx, |c, cx| c.focus(window, cx));
                }
            }),
        ];
        let mut this = Self {
            task_id,
            timeline,
            composer,
            focus: cx.focus_handle(),
            relay_tray: Default::default(),
            dock_scroll: Default::default(),
            dock_focus: cx.focus_handle(),
            last_dock_focus: None,
            revealed_size: None,
            find: None,
            editing_find: false,
            _subs: subs,
        };
        this.sync(cx);
        this
    }

    /// Le compositeur sait si une demande attend ; la recherche suit le fil.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let asking = AgentsStore::global(cx).read(cx).waiting(&self.task_id);
        self.composer.update(cx, |c, cx| c.set_asking(asking, cx));
        if let Some(find) = self.find.clone() {
            let (rows, turning) = {
                let t = self.timeline.read(cx);
                (t.shown_rows(), t.turning())
            };
            find.update(cx, |f, cx| f.set_shared_rows(rows, turning, cx));
        }
    }

    // Un clic sur la barre d'onglets ne doit pas changer le dernier champ utilisé.
    fn search_active(&self, window: &Window, cx: &App) -> bool {
        self.find.as_ref().is_some_and(|find| {
            find.read(cx).is_focused(window, cx)
                || (self.editing_find && !self.composer.focus_handle(cx).is_focused(window))
        })
    }

    pub fn position(&self, window: Option<&Window>, cx: &App) -> ThreadPosition {
        ThreadPosition {
            reading: self.timeline.read(cx).position(),
            find: self.find.as_ref().map(|view| view.read(cx).position(cx)),
            editing_find: window.map_or(self.editing_find, |w| self.search_active(w, cx)),
        }
    }

    /// Le champ que [`Self::resume_input`] focalise.
    pub fn input_focus_handle(&self, cx: &App) -> FocusHandle {
        match self.find.as_ref().filter(|_| self.editing_find) {
            Some(find) => find.read(cx).input_focus_handle(cx),
            None => self.composer.focus_handle(cx),
        }
    }

    /// Après un transfert, Entrée poursuit la recherche ou envoie le brouillon
    /// selon le champ utilisé avant le départ.
    pub fn resume_input(&self, window: &mut Window, cx: &mut App) {
        if let Some(find) = self.find.as_ref().filter(|_| self.editing_find) {
            find.update(cx, |f, cx| f.resume_input(window, cx));
        } else {
            self.composer.update(cx, |c, cx| c.focus(window, cx));
        }
    }

    pub fn restore(&mut self, position: ThreadPosition, window: &mut Window, cx: &mut Context<Self>) {
        self.timeline.update(cx, |t, cx| t.restore(position.reading, cx));
        if let Some(find) = position.find {
            self.ensure_find(Some(find), window, cx);
            self.editing_find = position.editing_find;
        }
    }

    fn ensure_find(&mut self, position: Option<FindPosition>, window: &mut Window, cx: &mut Context<Self>) -> Entity<FindBar> {
        match self.find.clone() {
            Some(find) => find,
            None => {
                let find = cx.new(|cx| FindBar::at(position, window, cx));
                cx.subscribe_in(&find, window, |this, _, ev: &FindEvent, window, cx| match ev {
                    FindEvent::Reveal(Some(target)) => {
                        let target = target.clone();
                        this.timeline.update(cx, |t, cx| t.reveal_hit(&target.query, &target.key, target.ordinal, &target.open, cx));
                    }
                    FindEvent::Reveal(None) => this.timeline.update(cx, |t, cx| t.clear_find(cx)),
                    FindEvent::Closed => this.close_find(None, window, cx),
                })
                .detach();
                self.find = Some(find.clone());
                self.timeline.update(cx, |t, cx| t.set_find_open(true, cx));
                self.sync(cx);
                cx.emit(FindVisibilityChanged);
                find
            }
        }
    }

    fn close_find(&mut self, back: Option<&FocusHandle>, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        self.editing_find = false;
        self.timeline.update(cx, |t, cx| t.set_find_open(false, cx));
        if let Some(back) = back {
            window.focus(back, cx);
        } else {
            self.composer.update(cx, |c, cx| c.focus(window, cx));
        }
        cx.emit(FindVisibilityChanged);
        cx.notify();
    }

    /// Seuls ces champs lient Échap à une action du fil avant les événements clavier.
    pub fn has_escape_binding(&self, window: &Window, cx: &App) -> bool {
        self.composer.focus_handle(cx).is_focused(window)
            || self.find.as_ref().is_some_and(|find| find.read(cx).is_focused(window, cx))
    }

    /// La recherche reste au-dessus de la fiche flottante, y compris ses boutons.
    pub fn body_has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
            && !window.context_stack().iter().any(|c| c.contains(super::find_bar::KEY_CONTEXT))
    }

    pub fn dismiss_menu(&self, window: &mut Window, cx: &mut App) -> bool {
        crate::widgets::menu::MenuState::dismiss_in(&self.focus, window, cx)
    }

    /// Échap devant une fiche ou une recherche, même après Tab hors de la barre.
    /// La sélection du compositeur reste prioritaire, sans passer par l’arrêt du tour.
    pub fn dismiss_overlay(&mut self, back: Option<&FocusHandle>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.composer.focus_handle(cx).is_focused(window)
            && self.composer.update(cx, |c, cx| c.dismiss_selection(window, cx))
        {
            return true;
        }
        if self.find.is_none() {
            return false;
        }
        self.close_find(back, window, cx);
        true
    }

    /// Ctrl+F : la barre de recherche en haut à droite du fil (ou son champ, si elle est ouverte).
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_text(None, window, cx);
    }

    /// Une recherche saisie ne cible pas un bloc particulier.
    pub fn find_text(&mut self, query: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let find = self.ensure_find(None, window, cx);
        self.editing_find = true;
        find.update(cx, |f, cx| {
            if let Some(query) = query {
                f.set_query(query, window, cx);
            }
            f.focus_input(window, cx);
        });
        cx.notify();
    }

    pub fn find_passage(&mut self, passage: &inser_agents::search::Passage, window: &mut Window, cx: &mut Context<Self>) {
        let find = self.ensure_find(None, window, cx);
        self.editing_find = true;
        find.update(cx, |f, cx| {
            f.set_passage(passage, window, cx);
            f.focus_input(window, cx);
        });
        cx.notify();
    }

    /// La barre de recherche ouverte, s'il y en a une.
    pub fn find_bar(&self) -> Option<&Entity<FindBar>> {
        self.find.as_ref()
    }

    /// Distance entre le haut du fil et le bas de la recherche, hors en-tête du volet.
    pub fn find_bottom(&self, cx: &App) -> f32 {
        self.find.as_ref().map_or(0.0, |_| FindBar::bottom(cx))
    }

    /// Retrait de fin commun aux messages et au compositeur, avant centrage de la colonne.
    pub fn set_lane_inset(&mut self, inset: f32, cx: &mut Context<Self>) {
        let inset = px(if inset.is_finite() { inset.max(0.0) } else { 0.0 });
        if self.timeline.read(cx).lane_inset != inset {
            self.timeline.update(cx, |timeline, cx| {
                timeline.lane_inset = inset;
                cx.notify();
            });
            cx.notify();
        }
    }

    pub fn task_id(&self) -> &SharedString {
        &self.task_id
    }

    pub fn timeline(&self) -> &Entity<Timeline> {
        &self.timeline
    }

    pub fn composer(&self) -> &Entity<Composer> {
        &self.composer
    }
}

impl Focusable for ThreadView {
    fn focus_handle(&self, _cx: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ThreadView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.editing_find = self.search_active(window, cx);
        let th = ThreadTheme::get(cx);
        let inset = self.timeline.read(cx).lane_inset;
        let reviewing_quote = super::references::QuoteDesk::global(cx).read(cx)
            .picking(&self.task_id).is_some_and(|p| p.previewing);
        let composer = self.composer.read(cx);
        let relay = composer.reviewing_relay();
        let room = composer.pane.unwrap_or_else(|| window.viewport_size());
        let selected = composer.queue_selected.clone();
        // ↑/↓ gardent le clavier au champ mais déplacent la cible dans la file.
        // À la fin de la sélection, révéler à nouveau le formulaire à sa taille actuelle.
        let navigating = selected.read(cx).is_some() && self.composer.focus_handle(cx).is_focused(window);
        let target = self.composer.downgrade();
        let store = AgentsStore::global(cx);
        let turn = store.read(cx).visible_turn(&self.task_id);
        let epoch = store.read(cx).epoch;
        let actions = std::rc::Rc::new(move |action, window: &mut Window, cx: &mut App| {
            let _ = target.update(cx, |c, cx| c.during_turn(action, turn, epoch, window, cx));
        });
        let tray = if relay { &self.relay_tray } else { &self.dock_scroll };
        let docks = super::dock_items(&self.task_id, selected, navigating, tray.clone(), room, actions, cx);
        // En fenêtre basse, guidage, file et formulaire peuvent dépasser ensemble.
        // Suivre le contrôle atteint au clavier, même au redimensionnement. Un clic
        // ne doit pas déplacer sa cible entre l’appui et le relâchement.
        let focus = window.focused(cx)
            .filter(|h| !relay && !navigating && self.dock_focus.contains(h, window))
            .map(|h| h.downgrade());
        let moved = self.last_dock_focus != focus;
        self.last_dock_focus = focus;
        if moved {
            self.revealed_size = None;
        }
        if (moved && self.last_dock_focus.is_some() && window.last_input_was_keyboard())
            || self.revealed_size.is_some_and(|size| size != room)
        {
            let index = if self.composer.read(cx).form_focus.contains_focused(window, cx) { docks.len() } else { 0 };
            self.dock_scroll.scroll_to_item(index);
            self.revealed_size = Some(room);
        }
        let thread = div()
            .id("agent-thread")
            .track_focus(&self.focus)
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .size_full()
            .overflow_hidden()
            .text_role(typography::BODY, cx)
            // Pas de fond ici ni dans la zone du bas : celui du volet a ses coins ronds, et
            // `overflow_hidden` ne rogne qu'en rectangle.
            .text_color(th.foreground)
            .child(
                div()
                    .relative()
                    .flex_1()
                    // Dernière ligne, barre d'actions et marge finale à la taille du texte.
                    .min_h(if relay { px(0.) } else if reviewing_quote { px(self.find_bottom(cx)) } else { th.rem(5.0) })
                    .min_w_0()
                    .w_full()
                    .overflow_hidden()
                    .child(self.timeline.clone())
                    .children(self.find.clone()),
            );
        let reveal = self.composer.read(cx).note_reveal.clone();
        let scroll = self.dock_scroll.clone();
        let dock = div()
            .when(!relay, |d| d.on_children_prepainted(move |_, w, _| {
                // Un formulaire à plusieurs remarques peut être plus haut que le
                // volet. Amener le contrôle atteint par Tab, une seule fois.
                let Some(item) = reveal.take() else { return };
                let area = scroll.bounds();
                let margin = px(5.);
                let delta = if item.top() < area.top() + margin || item.size.height >= area.size.height {
                    area.top() + margin - item.top()
                } else {
                    (area.bottom() - margin - item.bottom()).min(px(0.))
                };
                if delta != px(0.) {
                    let mut offset = scroll.offset();
                    offset.y = (offset.y + delta).min(px(0.));
                    scroll.set_offset(offset);
                    w.on_next_frame(|w, _| w.refresh());
                }
            }))
            .id("thread-dock")
            .test_support()
            .min_h_0()
            .flex()
            .flex_col()
            .w_full()
            // Pendant la relecture le fil cède sa place avant les commandes du bas.
            .max_h(relative(if relay || reviewing_quote { 0.98 } else { 0.78 }))
            .map(|d| if relay { d.overflow_hidden() } else { d.track_focus(&self.dock_focus).track_scroll(&self.dock_scroll).overflow_y_scroll() })
            .pt(px(if relay { 2. } else { 8. }));
        // La file garde son propre défilement, même quand son en-tête et une ligne
        // ne tiennent plus ensemble. Elle ne chasse pas les boutons du relais.
        let dock = if relay {
            dock.child(div().id("relay-tray").test_support().flex_none().max_h(relative(0.16)).track_scroll(&self.relay_tray).overflow_y_scroll().children(docks))
        } else {
            dock.children(docks)
        };
        let bar = super::reading::reading_bar(&self.task_id, true, &th, cx);
        if bar.is_some() { super::dictation::drawn(&self.task_id, window, cx) }
        let dock = dock.children(bar.map(|bar| div().flex_none().mb(px(6.)).child(bar))).child(self.composer.clone());
        // Hors de la zone du bas, qui rogne ce qui dépasse, et au-dessus de toutes ses cartes.
        let level = super::dictation::dictation_level(self.composer.read(cx).task_id(), px(0.), &th, cx);
        // Mesurer le volet courant, y compris pendant une transition de panneau.
        // La fenêtre et la largeur du fil dans l'image précédente peuvent être bien plus larges.
        container_query(move |size, _, _| {
            let (left, right) = lane_padding(&th, size.width, inset);
            thread
                .children(level.map(|level| div().flex_none().h_0().pl(left).pr(right).child(div().relative().w_full().child(level))))
                .child(dock.pl(left).pr(right))
        })
        .flex_1()
        .min_h_0()
        .min_w_0()
    }
}

#[cfg(test)]
mod geometry_tests;

#[cfg(test)]
mod origin_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;
    use gpui_kit::{AnyWindowHandle, Bounds, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::harness::{
        Block, DeltaKind, Entry, HarnessClient, PermissionMode, Role, mock::{MockHarness, MockOptions}, set_harness_client,
    };
    use inser_agents::persist::{Storage, set_storage};
    use inser_agents::store::Delta;

    pub(super) fn entry(seq: i64, role: Role, text: &str) -> Entry {
        Entry { v: 1, seq, ts_ms: seq, turn: Some(1), role, message: None, content: vec![Block::text(text)], origin: None }
    }

    pub(super) fn thread(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<AgentsStore>, Entity<ThreadView>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant()))));
            crate::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                let task = serde_json::from_value(serde_json::json!({
                    "taskId": "a", "repo": "/r", "engine": "codex", "state": "running"
                })).expect("session");
                s.tasks.insert("a".into(), task);
                s.models.insert("codex".into(), vec![]);
                s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Auto);
                s.rpc_protocol = Some(3);
                let log = s.logs.entry("a".into()).or_default();
                log.loaded = true;
                log.entries.push(entry(1, Role::User, "Été"));
                s
            });
            AgentsStore::set_global(cx, store.clone());
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(480.0)) })),
                ..Default::default()
            };
            let (window, thread) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| ThreadView::new("a", w, cx))).unwrap();
            (window, store, thread)
        })
    }

    #[gpui_kit::test]
    fn bash_les_anciens_fichiers_restent_retirables_et_le_texte_part_seul(cx: &mut TestAppContext) {
        use inser_agents::compose::drafts::{Draft, DraftsStore};
        use inser_agents::compose::attachments::draft_file;
        use inser_agents::harness::TaskState;

        let (window, store, thread) = thread(cx);
        let mock = MockHarness::new(MockOptions::instant());
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("composer-attach").is_some());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            DraftsStore::global(cx).update(cx, |d, cx| d.set_draft("a", Draft {
                text: "À conserver".into(), files: vec![draft_file("notes.txt", b"texte")],
            }, cx));
        }).unwrap();
        store.update(cx, |s, cx| {
            s.rpc_protocol = Some(4);
            s.bash = true;
            s.tasks.get_mut("a").unwrap().state = TaskState::Idle;
            s.meta.get_mut("a").unwrap().mode = Some(PermissionMode::Auto);
            cx.notify();
        });
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("composer-attach").is_none());
            assert!(w.find("composer-files-notice").label().unwrap().contains("Bash"));
            w.focus(&thread.read(cx).composer().focus_handle(cx), cx);
            w.press("enter", cx);
            assert!(store.read(cx).queues.is_empty());
            let draft = DraftsStore::global(cx).read(cx).draft("a");
            assert_eq!(draft.text, "À conserver");
            assert_eq!(draft.files[0].name, "notes.txt");
            w.click(("remove", 0usize), cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("composer-files-notice").is_none());
            w.focus(&thread.read(cx).composer().focus_handle(cx), cx);
            w.press("enter", cx);
            let queued = &store.read(cx).queues["a"].items;
            assert_eq!(queued.len(), 1);
            assert_eq!(queued[0].text, "À conserver");
            assert!(queued[0].files.is_empty());
        }).unwrap();
        // Tant que la connexion est en cours, la jauge reste absente.
        assert!(mock.calls_to("harness_journal").is_empty());
    }

    #[gpui_kit::test]
    fn la_jauge_suit_le_harness_connecte_et_ses_capacites(cx: &mut TestAppContext) {
        use inser_agents::harness::TaskState;
        use inser_agents::store::HarnessLink;
        let (window, store, _thread) = thread(cx);
        let mock = MockHarness::new(MockOptions::instant());
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        }).unwrap();
        store.update(cx, |s, cx| {
            s.tasks.get_mut("a").unwrap().state = TaskState::Idle;
            s.rpc_protocol = Some(4);
            s.bash = true;
            s.link = HarnessLink::Ready;
            s.harness_methods = Some(Default::default());
            cx.notify();
        });
        cx.run_until_parked();
        assert!(mock.calls_to("harness_journal").is_empty());
        store.update(cx, |s, cx| {
            s.harness_methods = Some(["harness_journal".into()].into());
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(mock.calls_to("harness_journal").len(), 1);
        store.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert_eq!(mock.calls_to("harness_journal").len(), 1);
        store.update(cx, |s, cx| {
            s.bash = false;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(mock.calls_to("harness_journal").len(), 2);
    }

    #[gpui_kit::test]
    fn bash_une_reprise_demande_un_mode_et_refuse_goal_sans_proposer_de_drapeau(cx: &mut TestAppContext) {
        use inser_agents::compose::drafts::DraftsStore;
        let (window, store, thread) = thread(cx);
        store.update(cx, |s, cx| {
            s.bash = true;
            s.rpc_protocol = Some(4);
            s.goal_protocol = Some(1);
            s.meta.get_mut("a").unwrap().mode = None;
            let mut external = entry(2, Role::User, "/goal envoyé en texte");
            // Un tour à lui, pas une consigne glissée dans celui d'avant.
            (external.ts_ms, external.turn) = (0, Some(2));
            s.logs.get_mut("a").unwrap().entries.push(external);
            cx.notify();
        });
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("composer-mode-notice").label().unwrap().contains("Bash"));
            assert!(w.find("user-msg-2:0").label().unwrap().contains("/goal envoyé en texte"));
            assert_eq!(w.find("working-status").label(), Some("Working…"));
            w.click("composer-mode", cx);
            assert_eq!(w.find(("mode", 2usize)).label(), Some("Yolo"));
            w.click(("mode", 0usize), cx);
            w.focus(&thread.read(cx).composer().focus_handle(cx), cx);
            w.input("/goal examiner", cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.press("enter", cx);
            assert!(store.read(cx).queues.is_empty());
            assert_eq!(DraftsStore::global(cx).read(cx).draft("a").text, "/goal examiner");
            assert_eq!(w.find("goal-refusal").label(), Some(inser_agents::thread::goals::bash_goal_unavailable()));
            assert!(w.try_find("goal-open-flags").is_none());
        }).unwrap();
    }

    #[gpui_kit::test]
    fn bash_connexion_https_sans_menu_de_portees(cx: &mut TestAppContext) {
        let (window, store, _) = thread(cx);
        store.update(cx, |s, cx| {
            s.bash = true;
            s.rpc_protocol = Some(4);
            s.denial_note_protocol = Some(1);
            s.cards.insert("https".into(), serde_json::from_value(serde_json::json!({
                "id":"https", "taskId":"a", "turn":1, "kind":"host_call", "name":"bash.https",
                "summary":"HTTPS", "input":{"host":"example.org","port":443}, "groupable":false
            })).unwrap());
            cx.notify();
        });
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let text = w.find("approval-text");
            assert!(text.label().unwrap().contains("example.org:443"));
            assert!(text.label().unwrap().contains("project data"));
            assert_eq!(w.find("approve-allow").label(), Some("Allow once"));
            assert_eq!(w.find("approve-deny").label(), Some("Deny"));
            assert!(w.try_find("approval-more-trigger").is_none());
            assert!(w.try_find("approve-allow-turn").is_none());
            assert!(w.try_find("approval-warning").is_none());
        }).unwrap();
    }

    /// Les cartes qui annoncent le tour (Docker de Bash et du Kernel, HTTPS de Bash) :
    /// l'avertissement en entier, la commande et son dossier, trois actions dont le tour en
    /// principal, et la portée `turn` envoyée au harness.
    #[gpui_kit::test]
    fn cartes_pour_le_tour_docker_et_https(cx: &mut TestAppContext) {
        use inser_agents::harness::harness_client;
        use inser_core::i18n::{Language, with_language};
        let (window, store, _) = thread(cx);
        let bash_warning = "Docker gives the agent your account's rights on this Mac: it can then read, change and delete your files, outside the project too, and use the network.";
        let kernel_warning = "Docker acts with your account's rights on this machine: a container or a build can read and change any of your files, not only this folder. Allowed for the turn, every Docker command runs without asking until the turn ends.";
        let cards = [
            (true, serde_json::json!({
                "id":"docker", "taskId":"a", "turn":1, "kind":"host_call", "name":"bash.docker", "summary":"Docker?",
                "input":{"command":"docker compose up -d postgres", "folder":"/r/shop", "warning":bash_warning, "allowForTurn":true},
                "groupable":false
            }), Some(("docker compose up -d postgres\nin /r/shop", "Every Docker command until this turn ends"))),
            (false, serde_json::json!({
                "id":"kdocker", "taskId":"a", "turn":1, "kind":"host_call", "name":"command.docker", "summary":"Docker?",
                "input":{"argv":["docker","compose","up","-d"], "cwd":"/r", "program":"/usr/local/bin/docker", "reason":"db",
                    "warning":kernel_warning, "allowForTurn":true},
                "groupable":true
            }), Some(("docker compose up -d\nin /r\nprogram: /usr/local/bin/docker\nreason: db",
                "Every Docker command until this turn ends, unless a secret file met since then requires approval again"))),
            (true, serde_json::json!({
                "id":"https", "taskId":"a", "turn":1, "kind":"host_call", "name":"bash.https", "summary":"HTTPS",
                "input":{"host":"api.stripe.com", "port":443, "allowForTurn":true}, "groupable":false
            }), None),
            // La connexion du noyau d'une session Kernel, groupable : jamais « toute la tâche ».
            (false, serde_json::json!({
                "id":"connect", "taskId":"a", "turn":1, "kind":"host_call", "name":"net.connect",
                "summary":"Connect to api.stripe.com:443.", "input":{"host":"api.stripe.com", "port":443, "allowForTurn":true},
                "groupable":true
            }), None),
        ];
        for (bash, card, docker) in cards {
            let id = card["id"].as_str().unwrap_or_default().to_owned();
            store.update(cx, |s, cx| {
                s.cards.clear();
                s.bash = bash;
                s.rpc_protocol = Some(if bash { 4 } else { 3 });
                s.cards.insert(id.clone(), serde_json::from_value(card).unwrap());
                cx.notify();
            });
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                match docker {
                    Some((text, help)) => {
                        let warning = if bash { bash_warning } else { kernel_warning };
                        assert_eq!(w.find("approval-warning").label(), Some(warning));
                        // À 720 × 480 le bloc est coupé : « Afficher tout » montre programme et motif.
                        if w.find("approval-text").label() != Some(text) {
                            w.click("approval-expand", cx);
                            w.render_frame(cx);
                        }
                        assert_eq!(w.find("approval-text").label(), Some(text));
                        assert_eq!(w.find("approve-allow-turn").description(), Some(help));
                    }
                    None => {
                        assert!(w.try_find("approval-warning").is_none());
                        assert!(w.find("approval-text").label().unwrap().contains("api.stripe.com:443"));
                        // Le Kernel précise qu'un fichier secret rencontré depuis fait redemander.
                        let expected = if bash {
                            "All connections to api.stripe.com:443 until this turn ends"
                        } else {
                            "All connections to api.stripe.com:443 until this turn ends, unless a secret file met since then requires approval again"
                        };
                        assert_eq!(w.find("approve-allow-turn").description(), Some(expected));
                    }
                }
                assert_eq!(w.find("approve-deny").label(), Some("Deny"));
                assert_eq!(w.find("approve-allow").label(), Some("Allow once"));
                assert_eq!(w.find("approve-allow-turn").label(), Some("Allow for this turn"));
                // Ni « Plus » ni « toute la tâche » : la carte ne donne jamais plus que le tour.
                assert!(w.try_find("approval-more-trigger").is_none());
                with_language(Language::French, || {
                    w.render_frame(cx);
                    assert_eq!(w.find("approve-deny").label(), Some("Refuser"));
                    assert_eq!(w.find("approve-allow").label(), Some("Autoriser une fois"));
                    assert_eq!(w.find("approve-allow-turn").label(), Some("Autoriser pour ce tour"));
                    if docker.is_some() {
                        assert!(w.find("approval-warning").label().unwrap().starts_with("Docker "));
                        assert!(w.find("approval-warning").label().unwrap().contains(" ton compte "));
                        assert!(w.find("approval-text").label().unwrap().contains("\ndans /r"));
                    }
                });
                w.render_frame(cx);
                w.click("approve-allow-turn", cx);
            }).unwrap();
            cx.run_until_parked();
            let calls = cx.update(|cx| harness_client(cx).mock().unwrap().calls_to("harness_answer"));
            let answer = calls.iter().find(|c| c["cardId"] == id.as_str()).unwrap_or_else(|| panic!("{id}"));
            assert_eq!((answer["decision"].as_str(), answer["scope"].as_str()), (Some("allow"), Some("turn")), "{id}");
        }
    }

    #[gpui_kit::test]
    fn reprise_rpc4_moteur_inconnu_le_choix_preserve_le_brouillon(cx: &mut TestAppContext) {
        use inser_agents::compose::drafts::DraftsStore;
        use inser_agents::harness::{TaskState, harness_client};

        let (window, store, thread) = thread(cx);
        store.update(cx, |s, cx| {
            s.rpc_protocol = Some(4);
            s.engine_switch_protocol = Some(1);
            s.engines = MockHarness::block_on(harness_client(cx).engines()).unwrap();
            s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Auto);
            let task = s.tasks.get_mut("a").unwrap();
            task.state = TaskState::Closed;
            task.engine.clear();
            task.instance = "instance-1".into();
            cx.notify();
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("engine-chip").label(), Some("Choose an engine"));
            assert!(w.try_find("model-chip").is_none());
            assert_eq!(w.find("composer-mode-notice").label(), Some(inser_agents::store::engine_required()));
            w.focus(&thread.read(cx).composer().focus_handle(cx), cx);
            w.input("Continuer ici", cx);
            w.press("enter", cx);
            assert!(store.read(cx).queues.is_empty());
            w.click("engine-chip", cx);
            w.click("engine-codex", cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("engine-chip").label().is_some_and(|s| s.contains("Codex")));
            assert!(w.try_find("model-chip").is_some());
            assert!(w.try_find("composer-mode-notice").is_none());
            assert_eq!(DraftsStore::global(cx).read(cx).draft("a").text, "Continuer ici");
            assert!(harness_client(cx).mock().unwrap().calls_to("harness_resume").is_empty());
        }).unwrap();
    }

    #[gpui_kit::test]
    fn les_commandes_globales_du_fil_detache_activent_la_principale_sans_deplacer_la_session(cx: &mut TestAppContext) {
        use inser_agents::settings::pages::{NamedPage, SettingsPage};
        use inser_agents::store::View;

        let (window, store, thread) = thread(cx);
        let (activations, _events) = crate::main_activations(&store, cx);
        store.update(cx, |s, cx| assert!(s.detach_session("a", cx)));
        cx.run_until_parked();
        for (i, command) in ["mcp", "chat", "goal"].into_iter().enumerate() {
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                w.focus(&thread.read(cx).composer().focus_handle(cx), cx);
                assert_eq!(activations.get(), i);
                if command == "goal" {
                    w.input("/goal examiner", cx);
                    w.press("enter", cx);
                    w.click("goal-open-flags", cx);
                } else {
                    w.input(&format!("/{command}"), cx);
                    w.click(format!(r#"Name("mentions")-c:{command}"#), cx);
                }
            }).unwrap();
            cx.run_until_parked();
            assert_eq!(activations.get(), i + 1, "{command}");
            store.read_with(cx, |s, _| {
                assert!(s.is_detached("a") && s.panes.is_empty() && s.queues.is_empty());
                match command {
                    "chat" => assert_eq!(s.view, View::Sessions),
                    "mcp" => assert_eq!(s.settings_page, SettingsPage::Named(NamedPage::Mcp)),
                    _ => assert_eq!(s.settings_page, SettingsPage::Named(NamedPage::Flags)),
                }
            });
        }
    }

    #[gpui_kit::test]
    fn le_focus_du_brouillon_reste_dans_la_bonne_session(cx: &mut TestAppContext) {
        let (window, _store, thread) = thread(cx);
        let source = cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let source = thread.focus_handle(cx);
            w.focus(&source, cx);
            source
        }).unwrap();
        for id in ["autre", "a"] {
            cx.update(|cx| ThreadNav::global(cx).update(cx, |nav, cx| nav.request_composer(id, source.clone(), cx)));
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert_eq!(thread.read(cx).composer().focus_handle(cx).is_focused(w), id == "a");
            }).unwrap();
        }
    }

    /// DEV-INS-309 : pendant une dictée, un brouillon qui change ailleurs redessine tous les champs.
    #[gpui_kit::test]
    fn dev_ins_309_un_texte_en_composition_survit_aux_autres_brouillons(cx: &mut TestAppContext) {
        use gpui_kit::EntityInputHandler as _;
        use inser_agents::compose::drafts::{Draft, DraftsStore};

        let (window, _store, thread) = thread(cx);
        let input = cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.focus(&thread.read(cx).composer().focus_handle(cx), cx);
            w.input("Corrige ", cx);
            thread.read(cx).composer().read(cx).input.clone()
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| input.update(cx, |s, cx| s.replace_and_mark_text_in_range(None, "le formulaire", None, w, cx))).unwrap();
        cx.run_until_parked();
        cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft("autre", Draft::text("ailleurs"), cx)));
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(input.read(cx).value(), "Corrige le formulaire");
            assert!(input.read(cx).is_composing(), "la dictée continue");
        });
        cx.update_window(window, |_, w, cx| input.update(cx, |s, cx| s.replace_text_in_range(None, "le formulaire.", w, cx))).unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(input.read(cx).value(), "Corrige le formulaire.", "une fois, sans doublon");
            assert_eq!(DraftsStore::global(cx).read(cx).draft("a").text, "Corrige le formulaire.");
        });
    }

    /// Vu dans l'app : le champ est recréé quand on revient à la conversation. Le téléchargement
    /// et la dictée en cours ne s'y voyaient plus, et le micro restait ouvert sans Stop.
    #[gpui_kit::test]
    fn dev_ins_309_la_dictee_suit_la_conversation_pas_le_champ(cx: &mut TestAppContext) {
        use crate::thread::dictation::tests::Lab;

        let (window, _store, first) = thread(cx);
        let task = cx.read(|cx| first.read(cx).composer().read(cx).task_id().to_owned());
        let lab = cx.update_window(window, |_, w, cx| {
            let lab = Lab::new(true, cx);
            w.render_frame(cx);
            w.click("composer-dictate", cx);
            lab
        }).unwrap();
        lab.listens(cx);
        // La même conversation, dans un champ neuf.
        let (again, back) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| {
            let back = cx.new(|cx| ThreadView::new(task.clone(), w, cx));
            w.focus(&back.read(cx).composer().focus_handle(cx), cx);
            back
        }).unwrap());
        cx.update_window(window, |_, w, _| w.remove_window()).unwrap();
        drop(first);
        cx.run_until_parked();
        cx.update_window(again, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("composer-dictate").label(), Some("Stop dictation"));
            assert!(w.try_find("dictation-level").is_some());
            w.click("composer-dictate", cx);
        }).unwrap();
        lab.writes("Corrige le bug.", cx);
        assert_eq!(cx.read(|cx| back.read(cx).composer().read(cx).input.read(cx).value().to_string()), "Corrige le bug.");
    }

    /// Vu dans l'app : posé au-dessus du champ, l'avis était coupé par la zone du bas du fil.
    #[gpui_kit::test]
    fn dev_ins_309_l_avis_de_dictee_reste_entier_au_dessus_du_micro(cx: &mut TestAppContext) {
        use crate::thread::dictation::tests::Lab;
        use inser_voice::protocol::{Event, Failure, News};

        let (window, _store, _thread) = thread(cx);
        let lab = cx.update_window(window, |_, w, cx| {
            let lab = Lab::new(true, cx);
            w.render_frame(cx);
            w.click("composer-dictate", cx);
            lab
        }).unwrap();
        lab.hears(News::Said(Event::Failed { id: Some(lab.id()), why: Failure::MicrophoneBlocked, detail: String::new(), kept: false }), cx);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let (dock, mic) = (w.find("thread-dock").bounds(), w.find("composer-dictate").bounds());
            let notice = w.find("dictation-notice").bounds();
            assert!(notice.top() >= dock.top() && notice.left() >= dock.left(), "{notice:?} dans {dock:?}");
            assert!(notice.bottom() <= mic.top(), "{notice:?} au-dessus de {mic:?}");
            assert!(w.find("dictation-privacy").bounds().right() <= notice.right());
        }).unwrap();
    }

    /// DEV-INS-309 : comme T3 Code, le micro devient Stop pendant l'écoute ; le texte arrive au curseur.
    #[gpui_kit::test]
    fn dev_ins_309_le_micro_devient_stop_et_ecrit_au_curseur(cx: &mut TestAppContext) {
        use crate::thread::dictation::tests::Lab;

        let (window, _store, thread) = thread(cx);
        let composer = cx.read(|cx| thread.read(cx).composer().clone());
        let label = |cx: &mut TestAppContext| cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.find("composer-dictate").label().unwrap().to_owned()
        }).unwrap();
        let text = |cx: &TestAppContext| cx.read(|cx| composer.read(cx).input.read(cx).value().to_string());
        let lab = cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("composer-dictate").is_none(), "aucune dictée sur ce système");
            let lab = Lab::new(true, cx);
            w.render_frame(cx);
            let field = composer.focus_handle(cx);
            w.focus(&field, cx);
            w.input("Corrige", cx);
            w.click("composer-dictate", cx);
            assert!(field.is_focused(w), "le champ garde le curseur");
            lab
        }).unwrap();
        assert_eq!(label(cx), "Starting dictation…");
        lab.listens(cx);
        assert_eq!(label(cx), "Stop dictation");
        cx.update_window(window, |_, w, cx| {
            let (level, dock) = (w.find("dictation-level").bounds(), w.find("thread-dock").bounds());
            assert!(level.bottom() <= dock.top(), "{level:?} au-dessus de {dock:?}");
            w.click("composer-dictate", cx);
        }).unwrap();
        assert_eq!(label(cx), "Transcribing…");
        lab.writes("le bug.", cx);
        assert_eq!((label(cx).as_str(), text(cx).as_str()), ("Dictate", "Corrige le bug."));
        cx.update(|cx| {
            let task = composer.read(cx).task_id().to_owned();
            assert_eq!(inser_agents::compose::drafts::DraftsStore::global(cx).read(cx).draft(&task).text, "Corrige le bug.", "gardé sans autre frappe");
        });
        // Le raccourci fait comme le bouton ; Échap jette la dictée sans arrêter l'agent.
        cx.update_window(window, |_, w, cx| w.press("secondary-shift-d", cx)).unwrap();
        lab.listens(cx);
        assert_eq!(label(cx), "Stop dictation");
        cx.update_window(window, |_, w, cx| w.press("escape", cx)).unwrap();
        assert_eq!(label(cx), "Dictate");
        assert!(!cx.read(|cx| composer.read(cx).stopping), "l'agent continue");
        assert_eq!(text(cx), "Corrige le bug.");
    }

    /// AC-102.2 : au milieu d'un brouillon, le texte dicté arrive au curseur et un seul « Annuler » le retire.
    #[gpui_kit::test]
    fn dev_ins_309_un_texte_dicte_au_milieu_s_annule_d_un_coup(cx: &mut TestAppContext) {
        use crate::thread::dictation::tests::Lab;

        let (window, _store, thread) = thread(cx);
        let composer = cx.read(|cx| thread.read(cx).composer().clone());
        let text = |cx: &TestAppContext| cx.read(|cx| composer.read(cx).input.read(cx).value().to_string());
        let lab = cx.update_window(window, |_, w, cx| {
            let lab = Lab::new(true, cx);
            w.render_frame(cx);
            w.focus(&composer.focus_handle(cx), cx);
            w.input("Corrige ici.", cx);
            for _ in 0..4 { w.press("left", cx); }
            w.click("composer-dictate", cx);
            lab
        }).unwrap();
        lab.listens(cx);
        cx.update_window(window, |_, w, cx| w.click("composer-dictate", cx)).unwrap();
        lab.writes("le bouton d'envoi", cx);
        assert_eq!(text(cx), "Corrige le bouton d'envoi ici.");
        cx.update_window(window, |_, w, cx| w.press("secondary-z", cx)).unwrap();
        assert_eq!(text(cx), "Corrige ici.");
    }

    /// AC-102.9, côté app : dix dictées plus tard, leur texte n'est que dans les brouillons.
    #[gpui_kit::test]
    fn dev_ins_309_un_texte_dicte_ne_reste_que_dans_le_brouillon(cx: &mut TestAppContext) {
        use crate::thread::dictation::tests::Lab;

        let (window, _store, thread) = thread(cx);
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            set_storage(cx, Storage::dir(dir.path().join("agents")));
            set_local_store(cx, LocalStore::dir(dir.path().join("compose")));
        });
        let composer = cx.read(|cx| thread.read(cx).composer().clone());
        let lab = cx.update_window(window, |_, w, cx| {
            let lab = Lab::new(true, cx);
            w.render_frame(cx);
            w.focus(&composer.focus_handle(cx), cx);
            lab
        }).unwrap();
        for n in 0..10 {
            cx.update_window(window, |_, w, cx| { w.render_frame(cx); w.click("composer-dictate", cx) }).unwrap();
            lab.listens(cx);
            cx.update_window(window, |_, w, cx| { w.render_frame(cx); w.click("composer-dictate", cx) }).unwrap();
            lab.writes(&format!("azimut {n}."), cx);
        }
        assert_eq!(cx.read(|cx| composer.read(cx).input.read(cx).value().matches("zimut").count()), 10);
        cx.executor().advance_clock(std::time::Duration::from_secs(5));
        cx.run_until_parked();
        let (mut dirs, mut holding) = (vec![dir.path().to_path_buf(), lab.home().to_path_buf()], Vec::new());
        while let Some(at) = dirs.pop() {
            for entry in std::fs::read_dir(at).unwrap().map(|e| e.unwrap()) {
                if entry.file_type().unwrap().is_dir() { dirs.push(entry.path()); continue }
                // Les modèles du banc sont des fichiers creux de plusieurs centaines de Mo.
                if entry.metadata().unwrap().len() > 1 << 20 { continue }
                if String::from_utf8_lossy(&std::fs::read(entry.path()).unwrap()).contains("zimut") { holding.push(entry.path()) }
            }
        }
        assert!(!holding.is_empty(), "le brouillon est gardé");
        for path in &holding { assert!(path.to_string_lossy().contains("draft"), "{path:?}") }
    }

    /// DEV-INS-309 : macOS peut valider le texte composé, puis transmettre l'Échap qui l'a fini.
    #[gpui_kit::test]
    fn dev_ins_309_l_echap_qui_finit_une_composition_n_arrete_pas_le_tour(cx: &mut TestAppContext) {
        use gpui_kit::EntityInputHandler as _;

        for validated_first in [false, true] {
            let (window, store, thread) = thread(cx);
            // Le brouillon du premier passage est enregistré : le second part d'un champ vide.
            cx.update(|cx| {
                let drafts = inser_agents::compose::drafts::DraftsStore::global(cx);
                drafts.update(cx, |d, cx| d.set_draft("a", Default::default(), cx));
            });
            cx.run_until_parked();
            let composer = cx.read(|cx| thread.read(cx).composer().clone());
            assert!(cx.read(|cx| store.read(cx).can_stop_turn("a")));
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                w.focus(&composer.focus_handle(cx), cx);
                let input = composer.read(cx).input.clone();
                input.update(cx, |s, cx| s.replace_and_mark_text_in_range(None, "le formulaire", None, w, cx));
            }).unwrap();
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| {
                if validated_first {
                    let input = composer.read(cx).input.clone();
                    input.update(cx, |s, cx| s.unmark_text(w, cx));
                }
            }).unwrap();
            cx.update_window(window, |_, w, cx| w.press("escape", cx)).unwrap();
            cx.read(|cx| {
                assert!(!composer.read(cx).stopping, "validé d'abord : {validated_first}");
                assert_eq!(composer.read(cx).input.read(cx).value(), "le formulaire");
            });
            // Le suivant, seul, arrête bien le tour.
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| w.press("escape", cx)).unwrap();
            assert!(cx.read(|cx| composer.read(cx).stopping), "validé d'abord : {validated_first}");
        }
    }

    /// DEV-INS-312 : le mode retenu par une règle se rejoint aux flèches, dit pourquoi, ne se choisit
    /// pas, et le fil resté au-dessus du plafond propose le mode permis sans perdre le choix d'avant.
    #[gpui_kit::test]
    fn un_mode_verrouille_reste_au_clavier_et_dit_pourquoi(cx: &mut TestAppContext) {
        use inser_agents::harness::{PolicyMode, PolicyRules};
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            let (window, store, _) = thread(cx);
            store.update(cx, |s, cx| {
                s.meta.get_mut("a").unwrap().mode = Some(PermissionMode::Full);
                s.impose_policy(Some("Exemple"), PolicyRules { max_mode: Some(PolicyMode::Auto), ..Default::default() });
                cx.notify();
            });
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert_eq!(w.find("composer-mode").label(), Some("Yolo"), "le choix reste montré");
                assert_eq!(w.find("composer-mode-notice").label(), Some("Exemple n’autorise pas le mode Yolo."));
                w.click("composer-mode", cx);
                let locked = w.find(("mode", 2usize)).label().unwrap().to_string();
                assert_eq!(locked, "Yolo · Réglé par Exemple.");
                // Ouvert sur Yolo, le menu reste ouvert à Entrée : le mode ne se prend pas.
                w.press("enter", cx);
                w.press("down", cx);
                w.press("up", cx);
                w.press("enter", cx);
                assert!(w.try_find(("mode", 2usize)).is_some());
                assert_eq!(store.read(cx).mode_choice.get("a"), None);
                w.press("escape", cx);
                w.click("composer-mode-instead", cx);
            }).unwrap();
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert_eq!(w.find("composer-mode").label(), Some("Auto"));
                assert!(w.try_find("composer-mode-instead").is_none());
            }).unwrap();
            // Règle retirée : Yolo se choisit de nouveau, sans relancer Inser.
            store.update(cx, |s, cx| {
                s.impose_policy(None, PolicyRules::default());
                cx.notify();
            });
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                w.click("composer-mode", cx);
                assert_eq!(w.find(("mode", 2usize)).label(), Some("Yolo"));
                w.click(("mode", 2usize), cx);
            }).unwrap();
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert_eq!(w.find("composer-mode").label(), Some("Yolo"));
                assert!(w.try_find("composer-mode-notice").is_none());
            }).unwrap();
        });
    }

    #[gpui_kit::test]
    fn echap_du_menu_revient_au_brouillon(cx: &mut TestAppContext) {
        let (window, _store, thread) = thread(cx);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let composer = thread.read(cx).composer().focus_handle(cx);
            w.focus(&composer, cx);
            w.render_frame(cx);
            w.click("composer-mode", cx);
            assert!(!composer.is_focused(w));
            w.press("escape", cx);
            assert!(w.try_find(("mode", 1usize)).is_none());
            assert!(composer.is_focused(w));
        }).unwrap();
    }

    #[gpui_kit::test]
    fn clic_sur_une_mention_apres_avoir_ferme_la_recherche(cx: &mut TestAppContext) {
        use inser_agents::compose::drafts::DraftsStore;

        let (window, store, thread) = thread(cx);
        store.update(cx, |s, cx| {
            let mut other = s.tasks["a"].clone();
            other.task_id = "b".into();
            s.tasks.insert("b".into(), other);
            s.rename_session("b", Some("Équipe"), cx);
        });
        cx.run_until_parked();
        let mention = r#"Name("mentions")-m:b"#;
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.focus(&thread.read(cx).composer().focus_handle(cx), cx);
            w.input("Voir @eq", cx);
            assert_eq!(w.find(mention).label(), Some("Équipe"));
            thread.update(cx, |thread, cx| thread.open_find(w, cx));
            w.render_frame(cx);
            assert!(w.try_find(mention).is_none());
            w.press("escape", cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click(mention, cx);
            assert!(thread.read(cx).composer().focus_handle(cx).is_focused(w));
            assert!(w.try_find(mention).is_none());
        }).unwrap();
        cx.run_until_parked();
        cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft("a").text, "Voir @Équipe "));
    }

    #[gpui_kit::test]
    fn confirmer_un_objectif_garde_le_clavier_dans_le_dialogue(cx: &mut TestAppContext) {
        let (window, store, thread) = thread(cx);
        store.update(cx, |s, _| s.goal_protocol = Some(1));
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let composer = thread.read(cx).composer().focus_handle(cx);
            w.focus(&composer, cx);
            w.render_frame(cx);
            w.input("/goal Vérifier la lisibilité", cx);
            w.press("enter", cx);
            assert_eq!(w.find("goal-cancel").focused(), Some(true));
            w.press("tab", cx);
            assert_eq!(w.find("goal-confirm-ok").focused(), Some(true));
            w.press("tab", cx);
            assert_eq!(w.find("goal-cancel").focused(), Some(true));
            w.press("shift-tab", cx);
            assert_eq!(w.find("goal-confirm-ok").focused(), Some(true));
            w.press("escape", cx);
            assert!(composer.is_focused(w));
            assert!(w.try_find("goal-confirm-ok").is_none());
            assert!(store.read(cx).goals_confirmed.is_empty());
        }).unwrap();
    }

    #[gpui_kit::test]
    fn une_approbation_relayee_garde_le_compteur_du_coordinateur(cx: &mut TestAppContext) {
        let (window, store, _thread) = thread(cx);
        for id in ["a-w1", "a", "a-w1"] {
            store.update(cx, |s, cx| {
                s.cards.insert("card-1".into(), serde_json::from_value(serde_json::json!({
                    "id": "card-1", "taskId": id, "turn": 1, "kind": "tool",
                    "name": "fs.write", "summary": "test", "groupable": true
                })).expect("demande"));
                cx.notify();
            });
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert!(w.try_find("approval-more-trigger").is_some());
                assert_eq!(w.try_find("working-status").is_some(), id != "a");
            }).unwrap();
        }
    }

    #[gpui_kit::test]
    fn une_approbation_traitee_rend_le_focus_au_compositeur(cx: &mut TestAppContext) {
        let (window, store, thread) = thread(cx);
        store.update(cx, |s, cx| {
            s.cards.insert("card-1".into(), serde_json::from_value(serde_json::json!({
                "id": "card-1", "taskId": "a", "turn": 1, "kind": "tool",
                "name": "fs.write", "summary": "test", "groupable": true
            })).expect("demande"));
            cx.notify();
        });
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click("approval-more-trigger", cx);
            assert!(w.try_find(("approval-more", 0usize)).is_some());
            store.update(cx, |s, cx| {
                s.cards.clear();
                cx.notify();
            });
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("approval-more-trigger").is_none());
            assert!(thread.read(cx).composer().focus_handle(cx).is_focused(w));
        }).unwrap();
    }

    #[gpui_kit::test]
    fn une_ancienne_session_en_ask_passe_en_plan(cx: &mut TestAppContext) {
        let (window, store, _thread) = thread(cx);
        store.update(cx, |s, cx| {
            s.meta.get_mut("a").unwrap().mode = Some(PermissionMode::Ask);
            cx.notify();
        });
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("composer-mode").label(), Some("Plan"));
            assert!(w.find("composer-mode-notice").label().is_some_and(|s| s.contains("read-only")));
            w.click("composer-mode", cx);
            let labels = [0usize, 1, 2].map(|i| w.find(("mode", i)).label().unwrap().to_string());
            assert_eq!(labels, ["Auto", "Plan", "Yolo"]);
            assert!(w.try_find(("mode", 3usize)).is_none());
            // Le menu s'ouvre sur Plan, qui est coché : monter d'un cran choisit Auto.
            w.press("up", cx);
            w.press("enter", cx);
            assert_eq!(store.read(cx).mode_choice.get("a"), Some(&PermissionMode::Auto));
            assert!(w.try_find("composer-mode-notice").is_none());
        }).unwrap();
    }

    #[gpui_kit::test]
    fn un_extrait_rouvert_revele_le_meme_mot_apres_chargement_du_fil(cx: &mut TestAppContext) {
        let (window, store, thread) = thread(cx);
        let find = cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            thread.update(cx, |t, cx| t.find_text(Some("fleur"), w, cx));
            thread.read(cx).find_bar().unwrap().clone()
        }).unwrap();
        cx.run_until_parked();
        let hits = Rc::new(std::cell::Cell::new(0));
        let track = hits.clone();
        let _events = cx.update(|cx| cx.subscribe(&find, move |_, event, _| {
            if let FindEvent::Reveal(Some(hit)) = event {
                assert_eq!(hit.query, "fleur");
                track.set(track.get() + 1);
            }
        }));
        store.update(cx, |s, cx| {
            s.logs.get_mut("a").unwrap().entries.push(entry(2, Role::Assistant, "Une fleur"));
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(hits.get(), 1);
        cx.update_window(window, |_, w, cx| thread.update(cx, |t, cx| t.find_text(Some("fleur"), w, cx))).unwrap();
        cx.run_until_parked();
        assert_eq!(hits.get(), 2, "le même extrait doit redéfiler jusqu'au mot");
    }

    #[gpui_kit::test]
    fn le_flux_et_la_recherche_partagent_les_lignes_jusqu_a_la_reponse(cx: &mut TestAppContext) {
        let (window, store, thread) = thread(cx);
        let (rows, find) = cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            thread.update(cx, |t, cx| t.open_find(w, cx));
            let find = thread.read(cx).find_bar().unwrap().clone();
            find.update(cx, |f, cx| f.set_query("ete", w, cx));
            assert_eq!(find.read(cx).count(), 1);
            (thread.read(cx).timeline().read(cx).shared_rows(), find)
        }).unwrap();
        for text in ["Début", "Début de l'été"] {
            store.update(cx, |s, cx| {
                s.logs.get_mut("a").unwrap().delta = Some(Delta { kind: DeltaKind::Text, text: text.into() });
                cx.notify();
            });
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert!(w.find("assistant-msg-delta").label().is_some_and(|label| label.contains(text)));
                assert!(Rc::ptr_eq(&rows, &thread.read(cx).timeline().read(cx).shared_rows()));
                assert_eq!(find.read(cx).count(), 1);
            }).unwrap();
        }
        store.update(cx, |s, cx| {
            let log = s.logs.get_mut("a").unwrap();
            log.delta = None;
            log.entries.push(entry(2, Role::Assistant, "Début de l'été"));
            cx.notify();
        });
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("assistant-msg-delta").is_none());
            assert_eq!(find.read(cx).count(), 2);
            assert!(!Rc::ptr_eq(&rows, &thread.read(cx).timeline().read(cx).shared_rows()));
        }).unwrap();
    }
}
