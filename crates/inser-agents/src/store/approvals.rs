//! Une carte peut être visible à la fois chez son travailleur et chez le coordinateur.
//! Les deux vues et le choix d'un mode doivent trancher la même demande une seule fois.

use inser_core::i18n::tr;
use inser_core::tr_format;

use super::*;
use crate::thread::approval::{bash_https, bash_mcp, turn_wide};

/// Une réponse venue d'un appareil associé, sous le même verrou.
pub(crate) mod device;
mod plan;
/// US43 · demandes d'action d'un client MCP, admises par les chemins locaux après décision.
mod external;

pub use plan::{plan_reading, recorded_decision};

enum Reply {
    Manual(AnswerDecision, Scope),
    ByMode,
    Refusal(String),
}

impl AgentsStore {
    pub fn answering_card(&self, id: &str) -> bool {
        self.rt.answering.contains(id)
    }

    pub fn card_write_diff_offered(&self, card: &Card) -> bool {
        card.kind == RequestKind::HostCall
            && card.name == "fs.write"
            && card.secret_request.is_none()
            && self.card_payload_protocol == Some(1)
            && self.card_write_diff_protocol == Some(1)
            // Bash ne donne aucun inventaire : ses deux annonces suffisent.
            && (self.is_bash() || self.settings_method_offered("harness_card_payload"))
            && self.cards.get(&card.id) == Some(card)
    }

    pub fn denial_note_offered(&self, card: &Card) -> bool {
        !self.is_bash() && !bash_https(card)
            && card.kind != RequestKind::Trust
            && self.denial_note_protocol == Some(1)
            && self.settings_method_offered("harness_answer")
            && self.cards.get(&card.id) == Some(card)
    }

    pub fn answer(&mut self, card_id: &str, decision: AnswerDecision, scope: Scope, cx: &mut Context<Self>) -> Task<()> {
        self.reply(card_id, Reply::Manual(decision, scope), cx)
    }

    pub(super) fn approve_by_mode(&mut self, id: &str, cx: &mut Context<Self>) -> Task<()> {
        if self.read_only_service().is_some() { return Task::ready(()) }
        self.reply(id, Reply::ByMode, cx)
    }

    pub fn deny_with_note(&mut self, card: &Card, note: String, cx: &mut Context<Self>) -> Task<()> {
        if !self.denial_note_offered(card) {
            Self::fail(cx, tr("You can no longer deny this request with a reason.", "Le refus avec un motif n’est plus disponible pour cette demande."));
            return Task::ready(());
        }
        self.reply(&card.id, Reply::Refusal(note), cx)
    }

    fn reply(&mut self, id: &str, reply: Reply, cx: &mut Context<Self>) -> Task<()> {
        let Some(card) = self.cards.get(id) else {
            Self::fail(cx, tr_format!("Card {id} is unknown or has already been handled.", "Carte {id} déjà traitée ou inconnue."));
            return Task::ready(());
        };
        let mcp = bash_mcp(card) && matches!(reply, Reply::Manual(..));
        // La carte dit elle-même que le harness prend le tour (`allowForTurn`), jamais plus.
        let turn = turn_wide(card) && matches!(reply, Reply::Manual(AnswerDecision::Allow, Scope::Turn));
        if (self.is_bash() || bash_https(card)) && !mcp && !turn && !matches!(reply, Reply::Manual(_, Scope::Once)) {
            Self::fail(
                cx,
                tr(
                    "Answer this request in the thread: once, or for this turn when the card offers it.",
                    "Réponds à cette demande dans le fil : une fois, ou pour ce tour quand la carte le propose.",
                ),
            );
            return Task::ready(());
        }
        // L'accord nomme le dossier montré sur la carte, pour elle seule. Le mode n'accorde
        // jamais une écriture hors du projet.
        let root_id = card.root.as_ref().map(|root| root.id.clone());
        if let Some(root) = &card.root
            && (matches!(reply, Reply::Manual(AnswerDecision::Allow, scope) if scope != Scope::Once)
                || (matches!(reply, Reply::ByMode) && !root.primary))
        {
            Self::fail(cx, tr(
                "In a session with several folders, each request is answered on its own.",
                "Dans une session à plusieurs dossiers, chaque demande se décide seule.",
            ));
            return Task::ready(());
        }
        let card_id = id.to_owned();
        if !self.rt.answering.insert(card_id.clone()) {
            return Task::ready(());
        }
        self.rt.answers.given(&card_id, match &reply {
            Reply::Manual(decision, _) => *decision,
            Reply::ByMode => AnswerDecision::Allow,
            Reply::Refusal(_) => AnswerDecision::Deny,
        });
        self.changed_volatile(cx);
        let generation = self.rt.generation;
        let client = Self::client(cx);
        let by_mode = matches!(reply, Reply::ByMode);
        let call = match reply {
            Reply::Refusal(note) => client.deny_with_note(id, note),
            Reply::Manual(decision, scope) => client.answer(AnswerCall { card_id: card_id.clone(), decision, scope, root_id }),
            Reply::ByMode => client.answer(AnswerCall { card_id: card_id.clone(), decision: AnswerDecision::Allow, scope: Scope::Once, root_id }),
        };
        cx.spawn(async move |this, cx| {
            // Une fermeture reçue avant la réponse fait foi, même si la réponse s'est perdue.
            if let Err(error) = call.await {
                let _ = this.update(cx, |s, cx| {
                    if generation == s.rt.generation && s.rt.answering.remove(&card_id) {
                        s.rt.answers.withdraw(&card_id);
                        s.changed_volatile(cx);
                        Self::fail(
                            cx,
                            if by_mode {
                                tr_format!(
                                    "Could not approve under the selected mode: {error}",
                                    "Approbation par le mode choisi refusée : {error}"
                                )
                            } else {
                                error
                            },
                        );
                    }
                });
            }
        })
    }
}
