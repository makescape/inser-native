//! US44 · un message venu d'un appareil associé.
//!
//! Il part comme celui d'un client MCP : même session, même moteur, même mode, sans rien élargir. Il
//! porte en plus le dernier tour que l'appareil a lu et une clé. Le daemon refuse si le fil a bougé
//! depuis, et ne le prend qu'une fois. Rien n'attend ici : un message refusé reste chez l'appareil.

use super::*;
use crate::compose::queue::occupied_refusal;
use crate::harness::client::SEND_ADMISSION_METHOD;

/// Un message à remettre à une session, à la suite du tour `after`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DeviceMessage {
    pub task_id: String,
    pub text: String,
    /// Le dernier tour lu, 0 pour aucun.
    pub after: u32,
    pub key: String,
    pub origin: Option<MessageOrigin>,
}

/// Ce qu'est devenu le message d'un appareil.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeviceSend {
    Taken,
    /// Le fil n'en est plus au tour que l'appareil a lu.
    Moved,
    /// Un tour est en cours, ou va commencer.
    Busy,
    /// La session n'est plus là.
    Gone,
    /// Le daemon a changé ou ne prend plus de message depuis que l'hôte l'a lu.
    Away,
    /// Refusé avant tout effet. La raison est montrée sur ce poste seulement.
    Refused,
    /// Parti, sans réponse claire du daemon.
    Uncertain,
}

/// Le refus des deux daemons quand `expectedTurn` n'est plus le dernier tour.
fn moved(error: &str) -> bool {
    error.contains("the session changed since the expected turn")
}

/// Leur refus quand un tour est en cours, tel quel ou traduit.
fn occupied(error: &str) -> bool {
    error.contains("the task is already working") || occupied_refusal(error) || crate::harness::bash_occupied(error)
}

impl AgentsStore {
    /// Le daemon connecté lie un message au tour lu et dit ensuite ce qu'il est devenu.
    pub(crate) fn device_messages_offered(&self) -> bool {
        self.session_method(SEND_ADMISSION_METHOD, self.session_protocols.send_admission_protocol)
            && self.read_only_service().is_none()
            && !self.switching_harness()
    }

    /// Remet `message` à sa session, une fois.
    pub(crate) fn send_from_device(
        &mut self,
        generation: u64,
        message: DeviceMessage,
        cx: &mut Context<Self>,
    ) -> Task<DeviceSend> {
        let id = message.task_id.clone();
        if generation != self.rt.generation || !self.device_messages_offered() {
            return Task::ready(DeviceSend::Away);
        }
        let Some(state) = self.tasks.get(&id).map(|t| t.state) else { return Task::ready(DeviceSend::Gone) };
        if matches!(state, TaskState::Starting | TaskState::Running) || self.rt.starting.contains(&id) || self.echoes.contains_key(&id) {
            return Task::ready(DeviceSend::Busy);
        }
        if self.released_by_bash(&id) {
            // Sa copie du dépôt a été libérée : la refaire se confirme sur ce poste.
            Self::fail(cx, tr(
                "A paired device sent a message to a session whose worktree was released. Reopen it here first.",
                "Un appareil associé a envoyé un message à une session dont la copie du dépôt a été libérée. Rouvre-la d'abord ici.",
            ));
            return Task::ready(DeviceSend::Refused);
        }
        // Le mode choisi ici pour le prochain message vaut pour celui-ci aussi, d'où qu'il vienne.
        let mode = self.mode_choice.get(&id).copied();
        let key = message.key.clone();
        let DeviceMessage { text, after, origin, .. } = message;
        let turn = self.send_turn_from(
            &id, text, Vec::new(), mode, None, None, None, Some(key.clone()), None, origin, false, Some(after), cx,
        );
        cx.spawn(async move |this, cx| {
            let Err(reason) = turn.await else { return DeviceSend::Taken };
            if moved(&reason) {
                return DeviceSend::Moved;
            }
            if occupied(&reason) {
                return DeviceSend::Busy;
            }
            // Une erreur ne dit pas toujours si le message est parti : le daemon, lui, le sait.
            let asked = this.update(cx, |s, cx| {
                (s.rt.generation == generation && s.link == HarnessLink::Ready).then(|| Self::client(cx).send_admitted(&id, &key))
            });
            let Ok(Some(asked)) = asked else { return DeviceSend::Uncertain };
            match asked.await {
                Ok(true) => DeviceSend::Taken,
                Ok(false) => {
                    cx.update(|cx| Self::fail(cx, reason));
                    DeviceSend::Refused
                }
                Err(_) => DeviceSend::Uncertain,
            }
        })
    }
}
