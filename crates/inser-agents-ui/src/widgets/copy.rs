//! Copie dans le presse-papiers, avec l'état « copié » le temps d'un délai (`thread/useCopy.ts`).
//!
//! Adapté du code source de T3 Code (MIT, © 2026 T3 Tools Inc.), projet non affilié.
//! Comportement de hooks/useCopyToClipboard.ts.

use std::time::Duration;

use gpui_kit::{App, AppContext as _, ClipboardItem, Context, ElementId, Entity, Task, Window};

/// Délai par défaut de l'état « copié ».
pub const COPY_TIMEOUT: Duration = Duration::from_millis(1200);

/// L'état d'un bouton Copier.
pub struct CopyState {
    copied: bool,
    timeout: Duration,
    timer: Option<Task<()>>,
}

impl CopyState {
    pub fn new(timeout: Duration) -> Self {
        Self { copied: false, timeout, timer: None }
    }

    pub fn copied(&self) -> bool {
        self.copied
    }

    /// Copie `text` ; « copié » le temps du délai (une nouvelle copie le relance).
    pub fn copy(&mut self, text: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        self.copied = true;
        let timeout = self.timeout;
        self.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(timeout).await;
            let _ = this.update(cx, |this, cx| {
                this.copied = false;
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// L'état de copie gardé par la fenêtre sous `id` (pour un élément sans vue propre).
pub fn use_copy(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Entity<CopyState> {
    window.use_keyed_state(id, cx, |_, _| CopyState::new(COPY_TIMEOUT))
}

/// Une nouvelle entité de copie (dans une vue).
pub fn copy_state(cx: &mut App) -> Entity<CopyState> {
    cx.new(|_| CopyState::new(COPY_TIMEOUT))
}
