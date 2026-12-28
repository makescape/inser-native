//! Le clavier des fenêtres posées sur l'onglet Agents (publier, libérer, supprimer, corriger…).
//!
//! Une action faite retire souvent le bouton qui l'a lancée, et le clavier part avec lui : Échap
//! n'atteint plus la fenêtre, et rien ne s'écrit non plus derrière elle. Deux pièces s'en chargent :
//!
//! - [`recover`], branché une fois par fenêtre de l'application, ramène dans la fenêtre du dessus le
//!   clavier d'un contrôle disparu, quelle qu'elle soit ;
//! - [`ModalFocus`] lui dit où : l'action principale ([`ModalFocus::main`]), sinon « Fermer »
//!   ([`ModalFocus::close`]), sinon la carte. Il y va aussi quand le contenu change d'étape
//!   ([`ModalFocus::show`]).
//!
//! Une action sans retour ou publique (supprimer, libérer, fusionner) n'est jamais `main` : une
//! Entrée de trop ne doit pas la lancer.

use std::hash::{Hash, Hasher as _};
use std::rc::{Rc, Weak};

use gpui_kit::{App, FocusHandle, Global, Window};

/// Les contextes de touches des superpositions, formulaires d'édition compris.
const OVERLAYS: [&str; 3] = ["AgentsOverlay", "AgentsPalette", "AgentsSettingsEditor"];

struct Keys {
    /// Ce qui tenait le clavier à l'ouverture.
    from: Option<FocusHandle>,
    card: FocusHandle,
    main: FocusHandle,
    close: FocusHandle,
    stage: std::cell::Cell<Option<u64>>,
}

impl Keys {
    fn aim(&self, window: &mut Window, cx: &mut App) {
        let target = [&self.main, &self.close].into_iter().find(|f| f.is_rendered(window)).unwrap_or(&self.card);
        window.focus(target, cx);
    }

    fn holds(&self, focus: &FocusHandle, window: &Window) -> bool {
        self.card.is_rendered(window) && (self.card == *focus || self.card.contains(focus, window))
    }
}

/// Les fenêtres ouvertes, la dernière en fin de liste.
#[derive(Default)]
struct Opened(Vec<Weak<Keys>>);

impl Global for Opened {}

/// Les poignées d'une fenêtre. Un contrôle désactivé ne porte ni `main` ni `close`.
pub struct ModalFocus(Rc<Keys>);

impl ModalFocus {
    /// La fenêtre s'ouvre : sa carte prend le clavier.
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        let stop = |cx: &mut App| cx.focus_handle().tab_stop(true);
        let keys = Rc::new(Keys { from: window.focused(cx), card: cx.focus_handle(), main: stop(cx), close: stop(cx), stage: Default::default() });
        window.focus(&keys.card, cx);
        let opened = &mut cx.default_global::<Opened>().0;
        opened.retain(|k| k.strong_count() > 0);
        opened.push(Rc::downgrade(&keys));
        Self(keys)
    }

    /// La carte entière : elle reçoit les touches de tout ce qu'elle contient.
    pub fn card(&self) -> &FocusHandle {
        &self.0.card
    }

    pub fn main(&self) -> &FocusHandle {
        &self.0.main
    }

    pub fn close(&self) -> &FocusHandle {
        &self.0.close
    }

    /// La fenêtre n'est plus montrée : le clavier revient là où il était. Pour celles que
    /// `AgentsView` pose, il s'en charge.
    pub fn closed(self, window: &mut Window, cx: &mut App) {
        if let Some(from) = self.0.from.clone() {
            window.defer(cx, move |window, cx| give_back(&from, window, cx));
        }
    }

    /// À chaque rendu, l'étape montrée. Une autre étape mène à son action, une fois dessinée ; une
    /// frappe ou une coche n'en est pas une et ne déplace rien.
    pub fn show(&self, stage: impl Hash, window: &mut Window, cx: &mut App) {
        let mut hasher = std::hash::DefaultHasher::new();
        stage.hash(&mut hasher);
        let stage = hasher.finish();
        if self.0.stage.replace(Some(stage)).is_none_or(|before| before == stage) {
            return;
        }
        let keys = Rc::downgrade(&self.0);
        window.defer(cx, move |window, cx| {
            // Une fenêtre ouverte entre-temps par-dessus garde son clavier.
            let Some(keys) = keys.upgrade().filter(|k| k.card.is_rendered(window)) else { return };
            // Le repli de l'application sur la vue entière contient la fenêtre : ce n'est pas un choix.
            if window.focused(cx).is_none_or(|f| !f.is_rendered(window) || keys.holds(&f, window) || f.contains(&keys.card, window)) {
                keys.aim(window, cx);
            }
        });
    }
}

/// À appeler depuis `on_focus_lost` : le contrôle qui tenait le clavier a disparu. Vrai si une
/// superposition encore montrée l'a repris.
pub fn recover(window: &mut Window, cx: &mut App) -> bool {
    if window.focused(cx).is_some_and(|f| f.is_rendered(window) && on_overlay(window)) {
        return true;
    }
    // Ce qui contenait le contrôle disparu et reste à l'écran.
    let Some(near) = window.focus_lost_restore_target(cx) else { return false };
    let opened = cx.try_global::<Opened>().map(|o| o.0.iter().rev().filter_map(Weak::upgrade).collect::<Vec<_>>()).unwrap_or_default();
    if let Some(keys) = opened.iter().find(|k| k.holds(&near, window)) {
        keys.aim(window, cx);
        return true;
    }
    let before = window.focused(cx);
    window.focus(&near, cx);
    if on_overlay(window) {
        return true;
    }
    match before {
        Some(before) => window.focus(&before, cx),
        None => window.blur(cx),
    }
    false
}

fn on_overlay(window: &Window) -> bool {
    window.context_stack().iter().any(|c| OVERLAYS.iter().any(|name| c.contains(name)))
}

/// La fenêtre s'est fermée : `from`, qui avait le clavier avant elle, le retrouve, sauf si un
/// autre contrôle l'a pris entre-temps. À appeler une fois l'écran redessiné sans elle.
pub fn give_back(from: &FocusHandle, window: &mut Window, cx: &mut App) {
    let taken = window.focused(cx).filter(|f| f.is_rendered(window));
    // Le repli de la fenêtre entière contient `from` : ce n'est pas un choix.
    if from.is_rendered(window) && taken.is_none_or(|f| f.contains(from, window)) {
        window.focus(from, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::base::{FocusTrapElement as _, TestSupportExt as _};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render,
        StatefulInteractiveElement as _, Styled as _, TestAppContext, div,
    };

    /// Un champ, et une fenêtre par-dessus : `go` fait l'action, puis il reste `next` et « Fermer ».
    /// Sans `keys`, une surface qui ne dit rien de ses boutons, comme la pile ou la revue publique.
    struct Scene {
        root: FocusHandle,
        field: FocusHandle,
        trap: FocusHandle,
        keys: Option<ModalFocus>,
        open: bool,
        done: bool,
        next: bool,
    }

    impl Render for Scene {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            if !self.open && let Some(keys) = self.keys.take() {
                keys.closed(window, cx);
            }
            if let Some(keys) = &self.keys {
                keys.show(self.done, window, cx);
            }
            let stop = |id: &'static str, focus: Option<&FocusHandle>, window: &mut Window, cx: &mut Context<Self>| {
                let own = super::super::settings_ui::keyed_focus(&id.into(), window, cx);
                div().id(id).test_support().track_focus(focus.unwrap_or(&own)).size_4()
            };
            let main = self.keys.as_ref().map(ModalFocus::main);
            let close = self.keys.as_ref().map(ModalFocus::close);
            let mut buttons = Vec::new();
            if !self.done {
                buttons.push(stop("go", main, window, cx).on_click(cx.listener(|this, _, _, cx| {
                    this.done = true;
                    cx.notify();
                })));
            } else if self.next {
                buttons.push(stop("next", main, window, cx));
            }
            buttons.push(stop("close", close, window, cx));
            let card = self.keys.as_ref().map_or(&self.trap, ModalFocus::card).clone();
            let modal = self.open.then(|| {
                div()
                    .id("card")
                    .key_context("AgentsOverlay")
                    .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                        if e.keystroke.key == "escape" {
                            this.open = false;
                            cx.notify();
                        }
                    }))
                    .children(buttons)
                    .focus_trap("trap", &card)
            });
            div().id("root").track_focus(&self.root).child(div().id("field").test_support().track_focus(&self.field).size_4()).children(modal)
        }
    }

    fn scene(cx: &mut TestAppContext, known: bool, next: bool) -> (AnyWindowHandle, Entity<Scene>) {
        let (window, view) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            gpui_kit::open_window(Default::default(), cx, |window, cx| {
                cx.new(|cx| {
                    cx.on_focus_lost(window, |_: &mut Scene, window, cx| {
                        recover(window, cx);
                    })
                    .detach();
                    let field = cx.focus_handle().tab_stop(true);
                    window.focus(&field, cx);
                    let keys = known.then(|| ModalFocus::new(window, cx));
                    Scene { root: cx.focus_handle(), field, trap: cx.focus_handle(), keys, open: true, done: false, next }
                })
            })
            .unwrap()
        });
        draw(cx, window);
        (window, view)
    }

    fn draw(cx: &mut TestAppContext, window: AnyWindowHandle) {
        for _ in 0..2 {
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        }
    }

    fn focused(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> bool {
        cx.update_window(window, |_, w, _| w.find(id).focused() == Some(true)).unwrap()
    }

    fn act(cx: &mut TestAppContext, window: AnyWindowHandle) {
        cx.update_window(window, |_, w, cx| w.click("go", cx)).unwrap();
        draw(cx, window);
    }

    #[gpui_kit::test]
    fn l_action_faite_mene_a_la_suivante_sinon_a_fermer(cx: &mut TestAppContext) {
        for (next, wanted) in [(true, "next"), (false, "close")] {
            let (window, view) = scene(cx, true, next);
            assert!(!focused(cx, window, "go"), "l'ouverture ne pointe pas l'action");
            act(cx, window);
            assert!(focused(cx, window, wanted), "{wanted}");
            cx.update_window(window, |_, w, cx| w.press("escape", cx)).unwrap();
            draw(cx, window);
            assert!(!view.read_with(cx, |v, _| v.open));
            assert!(focused(cx, window, "field"), "le clavier revient où il était");
        }
    }

    /// L'application a replié un clavier perdu sur la vue entière avant l'étape suivante : Échap
    /// atteint quand même la fenêtre.
    #[gpui_kit::test]
    fn un_repli_sur_la_vue_entiere_n_est_pas_un_choix(cx: &mut TestAppContext) {
        let (window, view) = scene(cx, true, false);
        cx.update_window(window, |_, w, cx| {
            view.update(cx, |v, cx| {
                w.focus(&v.root, cx);
                v.done = true;
                cx.notify();
            });
        })
        .unwrap();
        draw(cx, window);
        assert!(focused(cx, window, "close"));
        cx.update_window(window, |_, w, cx| w.press("escape", cx)).unwrap();
        draw(cx, window);
        assert!(!view.read_with(cx, |v, _| v.open));
    }

    /// Une étape qui n'a pas changé ne prend jamais le clavier à ce que l'utilisateur a choisi.
    #[gpui_kit::test]
    fn un_nouveau_rendu_ne_deplace_rien(cx: &mut TestAppContext) {
        let (window, view) = scene(cx, true, true);
        act(cx, window);
        cx.update_window(window, |_, w, cx| {
            let close = view.read(cx).keys.as_ref().unwrap().close().clone();
            w.focus(&close, cx);
        })
        .unwrap();
        view.update(cx, |_, cx| cx.notify());
        draw(cx, window);
        assert!(focused(cx, window, "close"));
    }

    /// La pile, la revue publique, l'objectif : rien à déclarer, Échap marche encore.
    #[gpui_kit::test]
    fn une_surface_quelconque_garde_le_clavier_d_un_bouton_disparu(cx: &mut TestAppContext) {
        let (window, view) = scene(cx, false, false);
        cx.update_window(window, |_, w, cx| {
            let trap = view.read(cx).trap.clone();
            w.focus(&trap, cx);
        })
        .unwrap();
        act(cx, window);
        cx.update_window(window, |_, w, cx| {
            assert!(view.read(cx).trap.is_focused(w));
            w.press("escape", cx);
        })
        .unwrap();
        draw(cx, window);
        assert!(!view.read_with(cx, |v, _| v.open));
    }
}
