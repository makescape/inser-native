//! US45 · une réponse venue d'un appareil associé.
//!
//! Elle passe par le verrou d'un clic (`Runtime::answering`) et par le même appel `harness_answer`,
//! portée « une fois ». Tout se décide sur le fil de l'interface : si le poste et l'appareil
//! répondent ensemble, le premier prend le verrou, l'autre apprend que c'est fait. Le daemon reste le
//! dernier arbitre : il ne prend qu'une réponse par carte.

use std::collections::HashMap;

use super::super::*;
use crate::harness::HarnessResult;

/// Réponses gardées au plus en attendant la fermeture de leur carte.
const KEPT: usize = 256;

/// Les réponses données sur ce poste, par carte.
#[derive(Default)]
pub(crate) struct Answers(HashMap<String, AnswerDecision>);

impl Answers {
    pub(super) fn given(&mut self, card: &str, decision: AnswerDecision) {
        if self.0.len() >= KEPT {
            self.0.clear();
        }
        self.0.insert(card.into(), decision);
    }

    pub(super) fn withdraw(&mut self, card: &str) {
        self.0.remove(card);
    }
}

/// Ce qu'est devenue la réponse d'un appareil.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeviceAnswer {
    Applied,
    /// La carte avait déjà sa réponse ; celle du poste, si elle est connue.
    Taken(Option<AnswerDecision>),
    /// La carte n'existe plus : tour arrêté ou délai du harness passé.
    Gone,
    /// L'accord se donne sur ce poste. Rien n'est parti.
    HereOnly,
    /// Refusée avant tout effet. La raison est montrée sur ce poste seulement.
    Refused,
    /// Partie, sans réponse claire du harness.
    Uncertain,
}

/// Une demande que seul ce poste approuve : écrire dans un dossier désigné d'une session à plusieurs
/// dossiers (l’appareil n’a pas vu lequel), faire confiance à un projet ou à son code, confier un secret.
pub(crate) fn approved_here_only(card: &Card) -> bool {
    // DEV-INS-322 : démarrer un serveur MCP qui exécute du code du projet est aussi une confiance.
    card.root.is_some() || card.kind == RequestKind::Trust || card.secret_request.is_some() || crate::thread::approval::mcp_start(card)
}

/// Les refus par lesquels les deux daemons certifient n'avoir rien fait.
fn untouched(error: &str) -> bool {
    [
        "already handled or unknown",
        "approval expired or the turn stopped",
        "déjà traitée ou inconnue",
    ]
    .iter()
    .any(|known| error.contains(known))
}

/// Les refus donnés avant d'avoir rien envoyé au daemon : la vérification du fichier visé et la perte
/// du droit d'écrire. Toute autre erreur laisse le doute : la réponse est peut-être partie.
fn unsent(error: &str) -> bool {
    [
        "Nothing was approved.",
        "Aucune écriture autorisée.",
        "Cannot verify the file for this write.",
        "Impossible de vérifier le fichier visé.",
        "Nothing was sent.",
        "Rien n'a été envoyé.",
        "rien n'a été envoyé.",
    ]
    .iter()
    .any(|known| error.contains(known))
}

impl AgentsStore {
    /// La connexion en cours : un numéro de carte ne vaut que pour elle.
    pub(crate) fn link_generation(&self) -> u64 {
        self.rt.generation
    }

    /// La réponse donnée ici à une carte qui vient de se fermer.
    pub(crate) fn answer_given(&self, card: &str) -> Option<AnswerDecision> {
        self.rt.answers.0.get(card).copied()
    }

    /// Répond une fois à `card_id` pour un appareil associé.
    pub(crate) fn answer_from_device(
        &mut self,
        generation: u64,
        card_id: &str,
        decision: AnswerDecision,
        cx: &mut Context<Self>,
    ) -> Task<DeviceAnswer> {
        let given = self.answer_given(card_id);
        let current = generation == self.rt.generation && self.link == HarnessLink::Ready;
        let card = self.cards.get(card_id).filter(|_| current && self.read_only_service().is_none());
        let Some(card) = card else {
            return Task::ready(given.map_or(DeviceAnswer::Gone, |d| DeviceAnswer::Taken(Some(d))));
        };
        if decision == AnswerDecision::Allow && approved_here_only(card) {
            return Task::ready(DeviceAnswer::HereOnly);
        }
        // Le refus nomme le dossier de la carte ; l'hôte rejetterait un accord sans lui.
        let root_id = card.root.as_ref().map(|root| root.id.clone());
        if !self.rt.answering.insert(card_id.to_owned()) {
            return Task::ready(DeviceAnswer::Taken(given));
        }
        self.changed_volatile(cx);
        let call = AnswerCall { card_id: card_id.to_owned(), decision, scope: Scope::Once, root_id };
        // Le message d'origine, non traduit : c'est lui qui certifie que rien n'a eu lieu.
        let answer = self.client_for(Some(crate::harness::AuditActor::Device), cx).call("harness_answer", serde_json::json!(call));
        let card_id = card_id.to_owned();
        cx.spawn(async move |this, cx| {
            let answer: HarnessResult<serde_json::Value> = answer.await;
            let Err(error) = answer else { return DeviceAnswer::Applied };
            let released = this.update(cx, |s, cx| {
                if generation == s.rt.generation && s.rt.answering.remove(&card_id) {
                    s.changed_volatile(cx);
                }
            });
            if released.is_err() {
                return DeviceAnswer::Uncertain;
            }
            if untouched(&error) {
                return DeviceAnswer::Gone;
            }
            if unsent(&error) {
                cx.update(|cx| Self::fail(cx, error));
                return DeviceAnswer::Refused;
            }
            DeviceAnswer::Uncertain
        })
    }
}
