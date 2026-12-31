//! La relecture et l'envoi partagent le verrou du profil. Une coupure laisse
//! toujours une trace qui impose une relecture avant un nouvel aperçu.

use super::{SquashDesk, SquashIntent, Stage};
use crate::persist::Storage;
use inser_core::session_panel::forge::tr;
use inser_core::session_panel::pr_ci::squash::{self, Block, ForgeError, SquashForge, SquashResult, SquashScope};
use serde::{Deserialize, Serialize};

/// Durée de validité d'un aperçu, contrôlée à l'envoi ([`Journal::send`]) ; la vue la lit par
/// [`SquashIntent::expires_at_ms`](super::SquashIntent::expires_at_ms).
pub(super) const EXPIRES_MS: i64 = 15 * 60 * 1000;

#[derive(Clone, Debug)]
pub struct Journal {
    store: Storage,
    key: String,
    scope: SquashScope,
}

#[derive(Serialize, Deserialize)]
struct Record {
    version: u8,
    intent: SquashIntent,
}

fn damaged() -> String {
    tr(
        "Merge record unreadable. Check GitHub before proceeding.",
        "Reçu de fusion illisible. Vérifie la PR sur GitHub avant de continuer.",
    )
    .into()
}

fn uncertain() -> String {
    tr(
        "Could not save the merge outcome. Reopen this pull request to check it.",
        "Impossible de conserver le résultat de la fusion. Rouvre cette pull request pour le vérifier.",
    )
    .into()
}

impl Journal {
    pub fn new(store: Storage, scope: SquashScope) -> Self {
        // Une seule mutation à la fois, même si deux sessions suivent la même PR.
        let key = format!(
            "inser.squash.{}.{}",
            crate::compose::excerpts::digest(&scope.profile),
            crate::compose::excerpts::digest(&scope.pr.key())
        );
        Self { store, scope, key }
    }

    fn lock(&self) -> Result<crate::persist::Guard, String> {
        self.store
            .guard(&self.key)
            .map_err(|_| {
                tr(
                    "Merge record busy or inaccessible. Check again.",
                    "Reçu de fusion occupé ou inaccessible. Relis la pull request.",
                )
            })?
            .ok_or_else(|| {
                tr(
                    "Durable storage is required for merging.",
                    "Le stockage durable est requis pour fusionner.",
                )
                .to_owned()
            })
    }

    fn store(&self, intent: &SquashIntent) -> Result<(), String> {
        self.store.set_durable(
            &self.key,
            &Record {
                version: 1,
                intent: intent.clone(),
            },
        )
    }

    fn read(&self) -> Result<Option<SquashIntent>, String> {
        let Some(raw) = self.store.try_get(&self.key)? else {
            return Ok(None);
        };
        let record: Record = serde_json::from_str(&raw).map_err(|_| damaged())?;
        let i = record.intent;
        let c = &i.consent;
        if record.version != 1
            || !c.intact()
            || c.scope.profile != self.scope.profile
            || !c.scope.pr.same(&self.scope.pr)
            || i.sent != 1
            || i.stage == Stage::Previewed
        {
            return Err(damaged());
        }
        if !self.scope.account.eq_ignore_ascii_case(&c.scope.account) {
            if i.locked() {
                return Err(tr(
                    "Check the outstanding merge with its original account.",
                    "Vérifie la fusion en attente avec son compte d’origine.",
                )
                .into());
            }
            return Ok(None);
        }
        if let Some(SquashResult::Merged(r)) = i.result()
            && (!r.pr.same(&c.scope.pr)
                || !r.account.eq_ignore_ascii_case(&c.scope.account)
                || r.base_ref != c.base_ref
                || r.head_sha != c.head_sha
                || r.source_ref != c.head_ref
                || r.path != c.path
                || r.merged_commit.is_empty())
        {
            return Err(damaged());
        }
        Ok(Some(i))
    }

    /// Une ligne « envoi » dont personne ne détient le verrou est une issue inconnue.
    pub fn reopen(&self, now: i64) -> Result<Option<SquashIntent>, String> {
        let _lock = self.lock()?;
        let Some(mut item) = self.read()? else { return Ok(None) };
        if item.stage == Stage::Sending {
            item.stage = Stage::Settled(SquashResult::ToVerify { reason: uncertain() });
            item.updated_at_ms = now;
            self.store(&item).map_err(|_| uncertain())?;
        }
        Ok(Some(item))
    }

    pub async fn review(&self, forge: &dyn SquashForge, now: i64) -> Result<SquashIntent, Vec<Block>> {
        let _lock = self.lock().map_err(|e| vec![Block::Unavailable(e)])?;
        if self
            .read()
            .map_err(|e| vec![Block::Unavailable(e)])?
            .is_some_and(|i| i.locked())
        {
            return Err(vec![Block::MustReconcile]);
        }
        let view = forge.observe(&self.scope).await.map_err(|error| {
            vec![match error {
                // La forge a répondu : c'est la demande qui a bougé, ou qu'Inser ne sait pas traiter.
                ForgeError::Unsupported(why) => Block::Unsupported(why),
                ForgeError::Forbidden(why) | ForgeError::Lost(why) | ForgeError::Unavailable(why) => Block::Unavailable(why),
            }]
        })?;
        let consent = squash::preview(&self.scope, &view, &forge.capabilities(), None)?;
        Ok(SquashIntent {
            consent,
            stage: Stage::Previewed,
            sent: 0,
            updated_at_ms: now,
        })
    }

    pub async fn send(&self, forge: &dyn SquashForge, shown: &SquashIntent, now: i64) -> Result<SquashIntent, String> {
        let _lock = self.lock()?;
        if self.scope != shown.consent.scope
            || shown.stage != Stage::Previewed
            || shown.sent != 0
            || !(0..EXPIRES_MS).contains(&now.saturating_sub(shown.updated_at_ms))
        {
            return Err(tr(
                "Review a fresh summary before confirming.",
                "Relis un récapitulatif à jour avant de confirmer.",
            )
            .into());
        }
        if let Some(previous) = self.read()? {
            if previous.locked() {
                return Err(Block::MustReconcile.text());
            }
            if previous.updated_at_ms >= shown.updated_at_ms || previous.result().is_some_and(SquashResult::merged) {
                return Err(Block::FingerprintMismatch.text());
            }
        }
        let mut desk = SquashDesk::default();
        desk.intents.insert(self.scope.key(), shown.clone());
        let consent = desk
            .begin(&self.scope, &shown.consent.fingerprint, now)
            .map_err(|_| Block::FingerprintMismatch.text())?;
        self.store(desk.intent(&self.scope).ok_or_else(damaged)?)?;
        let result = squash::execute(forge, &self.scope, &consent, now).await;
        desk.settle(&consent, result, now);
        let item = desk.intent(&self.scope).ok_or_else(damaged)?;
        self.store(item).map_err(|_| uncertain())?;
        Ok(item.clone())
    }

    /// Toujours une lecture, notamment après un accusé perdu ou une mise en file.
    pub async fn reread(&self, forge: &dyn SquashForge, now: i64) -> Result<SquashIntent, String> {
        let _lock = self.lock()?;
        let mut item = self.read()?.ok_or_else(damaged)?;
        if item.locked() {
            item.stage = Stage::Settled(squash::reconcile(forge, &item.consent, now).await);
            item.updated_at_ms = now;
            self.store(&item).map_err(|_| uncertain())?;
        }
        Ok(item)
    }
}
