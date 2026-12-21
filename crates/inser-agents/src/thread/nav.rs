//! Les demandes du clavier au fil de la session active (port de `thread/nav.ts`, AC-3.5) :
//! Ctrl+F ouvre la recherche, Alt+Page préc. / Alt+Page suiv. sautent d'un tour à l'autre (pas
//! Ctrl+Alt : AltGr sur un clavier français). Le registre des commandes pose la demande ; le fil de
//! la tâche la prend. Le saut suit Codescape (`thread/jump.rs`) : d'un message de l'utilisateur à
//! l'autre, puis le bout.
//!
//! Store : [`ThreadNav`] (`useThreadNav`), global, événement [`ThreadNavEvent`] à chaque demande.

use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, FocusHandle, Global};

/// Une demande : la tâche visée et un compteur, pour qu'une même demande répétée compte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavRequest {
    pub task_id: String,
    pub tick: u64,
    /// -1 : vers le haut ; 1 : vers le bas.
    pub direction: i8,
}

/// Une demande vient d'être posée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadNavEvent {
    Find(NavRequest),
    Jump(NavRequest),
    Decision(String),
    Request(crate::attention::AttentionKey),
    Compose { task_id: String, from: FocusHandle },
}

/// Le store des demandes au fil.
#[derive(Debug, Default)]
pub struct ThreadNav {
    pub find: Option<NavRequest>,
    pub jump: Option<NavRequest>,
}

impl EventEmitter<ThreadNavEvent> for ThreadNav {}

struct ThreadNavGlobal(Entity<ThreadNav>);
impl Global for ThreadNavGlobal {}

impl ThreadNav {
    /// Crée le store global (une fois).
    pub fn init(cx: &mut App) {
        if cx.try_global::<ThreadNavGlobal>().is_none() {
            let nav = cx.new(|_| ThreadNav::default());
            cx.set_global(ThreadNavGlobal(nav));
        }
    }

    /// Le store global (créé au besoin).
    pub fn global(cx: &mut App) -> Entity<ThreadNav> {
        Self::init(cx);
        cx.global::<ThreadNavGlobal>().0.clone()
    }

    /// Ctrl+F sur la tâche `task_id`.
    pub fn request_find(&mut self, task_id: &str, cx: &mut Context<Self>) {
        let request = NavRequest { task_id: task_id.into(), tick: self.find.as_ref().map_or(0, |r| r.tick) + 1, direction: 1 };
        self.find = Some(request.clone());
        cx.emit(ThreadNavEvent::Find(request));
        cx.notify();
    }

    /// Ouvrir la première demande en attente, sans sélectionner de réponse.
    pub fn request_decision(&mut self, task_id: &str, cx: &mut Context<Self>) {
        cx.emit(ThreadNavEvent::Decision(task_id.into()));
    }

    pub fn request_exact(&mut self, key:crate::attention::AttentionKey, cx:&mut Context<Self>) {
        cx.emit(ThreadNavEvent::Request(key));
    }

    /// La note de revue vient de rejoindre le brouillon. Une autre fenêtre ou un focus
    /// déplacé entre-temps ne doit pas recevoir le clavier.
    pub fn request_composer(&mut self, task_id: &str, from: FocusHandle, cx: &mut Context<Self>) {
        cx.emit(ThreadNavEvent::Compose { task_id: task_id.into(), from });
    }

    /// Alt+Page préc. (`-1`) / suiv. (`1`) sur la tâche `task_id`.
    pub fn request_jump(&mut self, task_id: &str, direction: i8, cx: &mut Context<Self>) {
        let request = NavRequest { task_id: task_id.into(), tick: self.jump.as_ref().map_or(0, |r| r.tick) + 1, direction };
        self.jump = Some(request.clone());
        cx.emit(ThreadNavEvent::Jump(request));
        cx.notify();
    }
}

/// Où l'on est : collé au bout, avant le premier tour, ou dans un tour (son message en haut ou non).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JumpPosition {
    Bottom,
    Before,
    Turn { index: usize, at_top: bool },
}

/// Où sauter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JumpTarget {
    Stay,
    Turn(usize),
    Bottom,
}

/// Le tour où sauter, parmi `count` messages de l'utilisateur.
pub fn destination(count: usize, position: JumpPosition, direction: i8) -> JumpTarget {
    if count == 0 {
        return JumpTarget::Stay;
    }
    match position {
        JumpPosition::Bottom => {
            if direction < 0 {
                JumpTarget::Turn(count - 1)
            } else {
                JumpTarget::Stay
            }
        }
        JumpPosition::Before => JumpTarget::Turn(0),
        JumpPosition::Turn { index, at_top } => {
            if direction < 0 {
                JumpTarget::Turn(index.saturating_sub(usize::from(at_top)))
            } else if index + 1 < count {
                JumpTarget::Turn(index + 1)
            } else {
                JumpTarget::Bottom
            }
        }
    }
}

/// Le délai de l'état « copié » d'un bouton Copier (port de `thread/useCopy.ts`, T3 :
/// `useCopyToClipboard`), en ms. La copie elle-même est faite par la vue (`cx.write_to_clipboard`).
pub const COPY_FEEDBACK_MS: u64 = 1200;

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

    #[test]
    fn destination_des_sauts() {
        assert_eq!(destination(0, JumpPosition::Bottom, -1), JumpTarget::Stay);
        assert_eq!(destination(3, JumpPosition::Bottom, -1), JumpTarget::Turn(2));
        assert_eq!(destination(3, JumpPosition::Bottom, 1), JumpTarget::Stay);
        assert_eq!(destination(3, JumpPosition::Before, 1), JumpTarget::Turn(0));
        assert_eq!(destination(3, JumpPosition::Turn { index: 0, at_top: true }, -1), JumpTarget::Turn(0));
        assert_eq!(destination(3, JumpPosition::Turn { index: 1, at_top: true }, -1), JumpTarget::Turn(0));
        assert_eq!(destination(3, JumpPosition::Turn { index: 1, at_top: false }, -1), JumpTarget::Turn(1));
        assert_eq!(destination(3, JumpPosition::Turn { index: 1, at_top: true }, 1), JumpTarget::Turn(2));
        assert_eq!(destination(3, JumpPosition::Turn { index: 2, at_top: true }, 1), JumpTarget::Bottom);
    }

    #[gpui_kit::test]
    fn une_demande_repetee_compte(cx: &mut TestAppContext) {
        let nav = cx.update(ThreadNav::global);
        nav.update(cx, |n, cx| n.request_find("desk-abc", cx));
        nav.update(cx, |n, cx| n.request_find("desk-abc", cx));
        nav.update(cx, |n, cx| n.request_jump("desk-abc", -1, cx));
        nav.read_with(cx, |n, _| {
            assert_eq!(n.find.as_ref().map(|r| r.tick), Some(2));
            assert_eq!(n.jump, Some(NavRequest { task_id: "desk-abc".into(), tick: 1, direction: -1 }));
        });
    }
}
