//! Un seul envoi et un seul motif par demande, même si le fil change de fenêtre.
//! Aucun champ de saisie, notamment celui du coffre, ne quitte la vue qui l'a créé.

use std::collections::HashMap;

use gpui_kit::{EntityId, Global};

use super::*;

#[derive(Default)]
struct Pending(HashMap<String, Entity<ApprovalState>>);
impl Global for Pending {}

pub(super) struct ApprovalState {
    owner: EntityId,
    epoch: u64,
    card: Card,
    pub(super) note: Option<SharedString>,
    pub(super) busy: Option<Busy>,
    /// Le store expurge la valeur avant de publier une erreur.
    pub(super) refused: Option<String>,
    _watch: Subscription,
}

impl ApprovalState {
    fn valid(&self, s: &AgentsStore, cx: &App) -> bool {
        self.epoch == s.epoch
            && AgentsStore::try_global(cx).is_some_and(|store| self.owner == store.entity_id())
            && s.cards.get(&self.card.id) == Some(&self.card)
    }

    pub(super) fn current(card: &Card, s: &AgentsStore, cx: &App) -> Option<Entity<Self>> {
        let state = cx.try_global::<Pending>()?.0.get(&card.id)?;
        let data = state.read(cx);
        (&data.card == card && data.valid(s, cx)).then(|| state.clone())
    }

    pub(super) fn for_card(card: &Card, cx: &mut App) -> Entity<Self> {
        let store = AgentsStore::global(cx);
        if let Some(state) = Self::current(card, store.read(cx), cx) {
            return state;
        }
        let state = cx.new(|cx| Self {
            owner: store.entity_id(),
            epoch: store.read(cx).epoch,
            card: card.clone(),
            note: None,
            busy: None,
            refused: None,
            // La carte peut être résolue pendant qu'aucune vue du fil n'est montée.
            _watch: cx.observe(&store, |this: &mut Self, store, cx| {
                let s = store.read(cx);
                if !this.valid(s, cx) {
                    if cx
                        .try_global::<Pending>()
                        .and_then(|pending| pending.0.get(&this.card.id))
                        == Some(&cx.entity())
                    {
                        cx.global_mut::<Pending>().0.remove(&this.card.id);
                    }
                    this.note = None;
                    this.refused = None;
                    cx.notify();
                    return;
                }
                let answering = s.answering_card(&this.card.id);
                let busy = answering.then_some(Busy::Answer);
                let discard_note =
                    this.note.is_some() && (answering || !s.denial_note_offered(&this.card));
                if this.busy != Some(Busy::Value) && this.busy != busy {
                    this.busy = busy;
                    cx.notify();
                }
                if discard_note {
                    this.note = None;
                    cx.notify();
                }
            }),
        });
        if store.read(cx).cards.get(&card.id) == Some(card) {
            cx.default_global::<Pending>()
                .0
                .insert(card.id.clone(), state.clone());
        }
        state
    }
}
