//! Le brouillon qui poursuit une conversation importée : il le dit, garde le moteur qui la tient
//! et peut redevenir un brouillon ordinaire. Le texte n'est jamais touché.

use inser_agents::model_visibility::same_engine;
use inser_ui::TokensExt as _;

use super::*;

impl QuickStart {
    /// La conversation n'existe que chez son fournisseur : un autre moteur ne la prendrait pas.
    pub(super) fn follow_continuation(&mut self, offered: &[EngineDescriptor], cx: &mut Context<Self>) {
        let Some(provider) = self.store.read(cx).continuation(self.slot).map(|link| link.provider) else { return };
        if same_engine(&self.engine) == provider.key() {
            return;
        }
        if let Some(engine) = offered.iter().find(|e| same_engine(&e.id) == provider.key()) {
            self.pick_engine(&engine.id, cx);
        }
    }

    /// Vrai, et le dit, si ce brouillon ne peut pas passer à `engine`.
    pub(super) fn continuation_holds_engine(&mut self, engine: &str, cx: &mut Context<Self>) -> bool {
        let held = self.store.read(cx).continuation(self.slot).map(|link| link.provider).filter(|p| p.key() != same_engine(engine));
        let Some(provider) = held.map(|p| p.label()) else { return false };
        self.refusal = Some((tr_format!(
            "This conversation continues with {provider} only. Cancel the continuation to choose another engine.",
            "Cette conversation se poursuit seulement avec {provider}. Annule la reprise pour choisir un autre moteur."
        ), false));
        cx.notify();
        true
    }

    pub(super) fn continuation_notice(&self, th: &ThreadTheme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = self.store.read(cx);
        if !s.has_continuation(self.slot) {
            return None;
        }
        let text = match s.continuation(self.slot) {
            Some(link) => {
                let (provider, title) = (link.provider.label(), shown_title(&link.title));
                tr_format!(
                    "Your message continues the {provider} conversation “{title}”. The original stays unchanged.",
                    "Ton message poursuit la conversation {provider} « {title} ». L’original reste inchangé."
                )
            }
            None => tr(
                "The link between this draft and an imported conversation is unreadable. Cancel it before sending.",
                "Le lien entre ce brouillon et une conversation importée est illisible. Annule-le avant d’envoyer.",
            ).into(),
        };
        let color = if s.continuation(self.slot).is_some() { th.muted_fg } else { th.warning_fg };
        let t = *cx.tokens();
        let cancel = text_action(
            "quick-start-continuation-cancel",
            tr("Cancel the continuation", "Annuler la reprise"),
            tr("Keep the text for a new conversation", "Garder le texte pour une nouvelle conversation"),
            t.fg,
            t.accent,
            cx.listener(|q, _, _, cx| {
                let slot = q.slot;
                q.refusal = q.store.update(cx, |s, cx| s.cancel_continuation(slot, cx)).err().map(|error| (error, false));
                q.intent += 1;
                cx.notify();
            }),
        );
        Some(notice_row("quick-start-continuation", Icon::new(Lucide::MessageSquare).with_size(px(14.0)).into_any_element(), color, text, vec![cancel], cx))
    }
}
