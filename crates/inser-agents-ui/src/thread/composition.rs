//! DEV-INS-309 : un texte en composition (dictée de macOS, accent en attente, saisie japonaise) est
//! déjà dans le champ, mais n'émet pas `InputEvent::Change`. Les deux champs d'une consigne, celui
//! d'un fil et celui d'une nouvelle session, le suivent ici : leur brouillon ne prend pas de retard
//! et l'Échap qui le termine n'est pas un ordre pour l'agent.

use gpui_kit::component::input::TextareaState;
use gpui_kit::{App, Entity, EntityInputHandler as _, Window};

#[derive(Default)]
pub struct Composition {
    active: bool,
    ended: bool,
}

/// Ce que le champ doit faire après un changement de son état.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Followed {
    /// Enregistrer le texte affiché : il a pu changer sans `Change`, abandon compris.
    pub save: bool,
    /// La composition vient de finir : appeler [`Composition::settle`] au tour de boucle suivant.
    pub ended: bool,
}

impl Composition {
    /// `composing` : l'état du champ, à chacune de ses notifications.
    pub fn follow(&mut self, composing: bool) -> Followed {
        let was = std::mem::replace(&mut self.active, composing);
        let ended = was && !composing;
        self.ended |= ended;
        Followed { save: composing || was, ended }
    }

    /// L'Échap reçu maintenant termine la composition : le garder, et la clore dans le champ, qui
    /// ne recevra pas la touche. macOS peut aussi valider le texte d'abord et ne transmettre la
    /// touche qu'ensuite, dans le même événement.
    pub fn takes_escape(&self, input: &Entity<TextareaState>, window: &mut Window, cx: &mut App) -> bool {
        if self.active {
            input.update(cx, |s, cx| s.unmark_text(window, cx));
        }
        self.active || self.ended
    }

    /// L'événement qui a fini la composition est passé : l'Échap suivant est un autre geste.
    pub fn settle(&mut self) {
        self.ended = false;
    }
}
