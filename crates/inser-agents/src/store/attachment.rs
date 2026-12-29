//! US44 · T231 · Les intentions du poste envers des hôtes Agents distants.
//!
//! Tout est qualifié par l'hôte d'origine : un brouillon est rangé sous
//! [`remote_key`]`(hôte, session)`, jamais sous le seul identifiant de session, que deux hôtes
//! homonymes peuvent partager. Il n'y a aucune file : un brouillon part sur un geste explicite,
//! vers l'hôte qui le qualifie, ou reste là. Sa clé d'idempotence est fixée à la saisie : un
//! double envoi rend le même reçu ; après une réponse perdue, il attend le rapprochement.
//!
//! Le cache de l'hôte (sessions, fils, curseurs) vit dans le [`Desk`] de `inser-core` : il se
//! reconstruit depuis un instantané après un trou de journal et se purge à la révocation. Le
//! brouillon, texte de l'utilisateur, survit à la rupture comme à la révocation pour être copié,
//! mais ne peut plus partir tant que l'hôte n'est pas de nouveau associé.

use std::collections::BTreeMap;

use inser_core::harness::attachment::client::{Blocked, Desk, Draft, LinkState};
use inser_core::harness::attachment::{Code, Receipt, Transport, remote_key};

/// Un message préparé pour une session d'un hôte précis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteDraft {
    pub host_id: String,
    pub session_id: String,
    pub text: String,
    key: String,
    target: Option<((u64, u32), u32)>,
    /// Ce qui a empêché le dernier envoi.
    pub blocked: Option<Blocked>,
}

impl RemoteDraft {
    pub fn key(&self) -> &str {
        &self.key
    }
}

/// Le poste, ses hôtes rattachés et ses brouillons distants.
pub struct RemoteWork {
    desk: Desk,
    drafts: BTreeMap<String, RemoteDraft>,
    edits: u64,
}

impl RemoteWork {
    pub fn new(desk: Desk) -> Self {
        Self {
            desk,
            drafts: BTreeMap::new(),
            edits: 0,
        }
    }

    pub fn desk(&self) -> &Desk {
        &self.desk
    }

    pub fn draft(&self, host_id: &str, session_id: &str) -> Option<&RemoteDraft> {
        self.drafts.get(&remote_key(host_id, session_id))
    }

    pub fn drafts(&self) -> impl Iterator<Item = &RemoteDraft> {
        self.drafts.values()
    }

    /// Saisie d'un brouillon. Un autre texte est un autre message : nouvelle clé. Un texte vide
    /// retire le brouillon, sauf s'il attend un rapprochement.
    pub fn edit(&mut self, host_id: &str, session_id: &str, text: &str, now_ms: i64) {
        let slot = remote_key(host_id, session_id);
        let waiting = self.waiting(host_id, self.drafts.get(&slot).map(|d| d.key.as_str()));
        if waiting {
            return;
        }
        if text.is_empty() {
            self.drafts.remove(&slot);
            return;
        }
        if self.drafts.get(&slot).is_some_and(|d| d.text == text) {
            return;
        }
        let target = self.desk.remote(host_id).and_then(|r| {
            let w = r.welcome()?;
            let entry = r.sessions().iter().find(|s| s.session_id == session_id)?;
            Some(((w.owner_generation, w.grant_version), entry.turn))
        });
        self.edits += 1;
        let key = format!("{}:draft:{now_ms}:{}", self.desk.device(), self.edits);
        self.drafts.insert(
            slot,
            RemoteDraft {
                host_id: host_id.into(),
                session_id: session_id.into(),
                text: text.into(),
                key,
                target,
                blocked: None,
            },
        );
    }

    /// Ce brouillon est-il l'effet incertain de cet hôte ?
    fn waiting(&self, host_id: &str, key: Option<&str>) -> bool {
        let pending = self.desk.remote(host_id).and_then(|r| r.uncertain());
        key.is_some_and(|k| pending.is_some_and(|p| p.key == k))
    }

    pub fn attach(&mut self, host_id: &str, label: &str) {
        self.desk.attach(host_id, label);
    }

    pub fn sync(&mut self, t: &mut dyn Transport, host_id: &str, sessions: &[&str], now_ms: i64) -> Result<(), Code> {
        self.desk.sync(t, host_id, sessions, now_ms)
    }

    /// Envoie le brouillon de `(hôte, session)` vers cet hôte seulement. En cas de refus, le texte
    /// reste et la raison est gardée.
    pub fn send(
        &mut self,
        t: &mut dyn Transport,
        host_id: &str,
        session_id: &str,
        now_ms: i64,
    ) -> Result<Receipt, Blocked> {
        let slot = remote_key(host_id, session_id);
        let Some(draft) = self.drafts.get(&slot).cloned() else {
            return Err(Blocked::Empty);
        };
        let Some((grant, turn)) = draft.target else {
            return Err(Blocked::Refused(Code::NotPaired));
        };
        let attempt = Draft {
            session: &draft.session_id,
            text: &draft.text,
            key: &draft.key,
            turn: Some(turn),
            grant: Some(grant),
        };
        let result = self.desk.send_draft(t, &draft.host_id, attempt, now_ms);
        match &result {
            Ok(_) => {
                self.drafts.remove(&slot);
            }
            Err(blocked) => {
                if let Some(d) = self.drafts.get_mut(&slot) {
                    d.blocked = Some(*blocked);
                }
            }
        }
        result
    }

    /// Rapproche l'effet incertain d'un hôte. Un reçu retire le brouillon envoyé ; un
    /// `receipt_unknown` le laisse sous une clé neuve, pour un nouvel envoi explicite : l'hôte
    /// n'acceptera plus l'ancienne, même si la première demande lui arrive en retard.
    pub fn reconcile(&mut self, t: &mut dyn Transport, host_id: &str) -> Option<Result<Receipt, Blocked>> {
        let key = self.desk.remote(host_id)?.uncertain()?.key.clone();
        let result = self.desk.reconcile(t, host_id)?;
        match &result {
            Ok(receipt) => self
                .drafts
                .retain(|_, d| !(d.host_id == host_id && d.key == receipt.key)),
            Err(blocked) => {
                for d in self
                    .drafts
                    .values_mut()
                    .filter(|d| d.host_id == host_id && d.key == key)
                {
                    d.blocked = Some(*blocked);
                    if *blocked == Blocked::Refused(Code::ReceiptUnknown) {
                        self.edits += 1;
                        let start = key.rsplit_once(':').map_or(key.as_str(), |(start, _)| start);
                        d.key = format!("{start}:{}", self.edits);
                    }
                }
            }
        }
        Some(result)
    }

    /// L'hôte peut-il encore recevoir ce brouillon un jour sans nouvelle association ?
    pub fn orphaned(&self, draft: &RemoteDraft) -> bool {
        self.desk.remote(&draft.host_id).is_none_or(|r| {
            r.state().closed()
                || r.state() == LinkState::Unknown
                || draft.target.is_none_or(|(scope, _)| {
                    r.welcome()
                        .is_none_or(|w| scope != (w.owner_generation, w.grant_version))
                })
        })
    }
}

#[cfg(test)]
#[path = "attachment/tests.rs"]
mod tests;
