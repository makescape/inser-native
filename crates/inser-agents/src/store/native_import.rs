//! Reprise native d'une conversation importée (US34, AMONT-3) : ce que l'hôte annonce, la
//! vérification avant de la proposer, et le brouillon dont le premier message la poursuivra.
//!
//! Le lien appartient au brouillon, pas à l'écran : il survit à une navigation, à une réponse
//! perdue et à une relance. Tant qu'il existe, ce texte ne peut partir que dans cette
//! conversation. Un refus le garde, et rien ne le remplace par un récapitulatif.

use inser_core::backend::imports::HistoryProvider;
use serde::{Deserialize, Serialize};

use super::*;
use crate::compose::storage::{StoreName, local_store};
use crate::catalog::folder_key;
use crate::derive::session_project;
use crate::harness::native_import::{
    CHECK_METHOD, ImportStart, NativeImport, NativeImportAnswer, NativeImportCheck, NativeImportRefusal, NativeImportRefused,
};
use crate::model_visibility::same_engine;
use crate::persist::imports::{HostResumeContract, NativeRefusal, ThreadEntry};

/// La conversation que le premier message d'un brouillon poursuivra.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Continuation {
    pub provider: HistoryProvider,
    pub conversation_id: String,
    pub revision: String,
    pub title: String,
    pub project: String,
    /// L'hôte et son profil : une autre session ailleurs n'est pas la même.
    profile: String,
    account_binding: String,
}

/// Les liens par brouillon ; `None` : gardé mais illisible, à annuler avant tout envoi.
#[derive(Default)]
pub(super) struct Continuations {
    drafts: BTreeMap<DraftSlot, Option<Continuation>>,
    loaded: bool,
}

fn storage_failure() -> String {
    tr(
        "The link between this draft and the conversation could not be saved. Check local storage and try again.",
        "Impossible d’enregistrer le lien entre ce brouillon et la conversation. Vérifie le stockage local et réessaie.",
    )
    .into()
}

pub(super) fn draft_only() -> String {
    tr(
        "This draft continues an imported conversation. Send it as an ordinary first message, or cancel the continuation.",
        "Ce brouillon poursuit une conversation importée. Envoie-le comme premier message ordinaire, ou annule la reprise.",
    )
    .into()
}

impl AgentsStore {
    /// Ce que l'hôte annonce pour ce fournisseur, avant toute question sur une conversation.
    pub fn native_import_offer(&self, provider: HistoryProvider) -> Result<(), NativeRefusal> {
        let known = &self.session_protocols;
        if !self.session_method(CHECK_METHOD, known.native_import_protocol) {
            return Err(NativeRefusal::NoHostContract);
        }
        match known.native_import_providers.iter().find(|p| p.provider == provider) {
            Some(offer) if offer.resumable => Ok(()),
            Some(offer) => Err(NativeRefusal::Host(offer.refused.as_ref().map_or(NativeImportRefusal::Unknown, |r| r.code))),
            None => Err(NativeRefusal::NoHostContract),
        }
    }

    /// Le moteur proposé qui tient les conversations de ce fournisseur.
    fn import_engine(&self, provider: HistoryProvider) -> Option<String> {
        crate::defaults::offered_engines(&self.engines).into_iter().find(|e| same_engine(&e.id) == provider.key()).map(|e| e.id.clone())
    }

    /// Demande à l'hôte si ce fil peut être poursuivi, avec le compte des réglages ou `picked`.
    /// Lecture seule : ni session, ni tour.
    pub fn check_native_import(&self, thread: &ThreadEntry, picked: Option<&str>, cx: &mut Context<Self>) -> Task<Result<HostResumeContract, String>> {
        let provider = thread.provider;
        let refused = |code| HostResumeContract::refused(provider, NativeImportRefused { code, reason: String::new(), task_id: None });
        if let Err(refusal) = self.native_import_offer(provider) {
            return Task::ready(match refusal {
                NativeRefusal::Host(code) => Ok(refused(code)),
                other => Err(other.label().into()),
            });
        }
        let Some(engine) = self.import_engine(provider) else {
            return Task::ready(Ok(refused(NativeImportRefusal::EngineUnsupported)));
        };
        let kept = crate::defaults::TaskDefaultsStore::global(cx).read(cx).defaults.accounts.get(same_engine(&engine)).cloned();
        let check = NativeImportCheck {
            repo: session_project(thread.destination.clone()),
            account: crate::defaults::account_for(picked, kept.as_ref(), &self.session_accounts(&engine)),
            engine,
            instance: None,
            native_import: NativeImport {
                provider,
                external_id: thread.conversation_id.clone(),
                revision: thread.revision.clone(),
                account_binding: None,
            },
        };
        let answer = Self::client(cx).check_native_import(check);
        cx.spawn(async move |_, _| {
            Ok(match answer.await? {
                NativeImportAnswer::Ready(ready) => HostResumeContract::ready(provider, ready.account_binding),
                NativeImportAnswer::Refused(refused) => HostResumeContract::refused(provider, refused),
            })
        })
    }

    /// Réserve un brouillon libre à la suite de ce fil. Rien n'est envoyé.
    pub fn continue_import(&mut self, thread: &ThreadEntry, contract: &HostResumeContract, cx: &mut Context<Self>) -> Result<(DraftSlot, String), String> {
        self.load_continuations(cx);
        self.native_import_offer(thread.provider).map_err(|refusal| refusal.label().to_owned())?;
        let account_binding = contract.account_binding(thread).map_err(|refusal| refusal.label().to_owned())?;
        let link = Continuation {
            provider: thread.provider,
            conversation_id: thread.conversation_id.clone(),
            revision: thread.revision.clone(),
            title: thread.title.clone(),
            project: session_project(thread.destination.clone()),
            profile: self.draft_profile(),
            account_binding,
        };
        // Le même fil redemandé retrouve son brouillon et son texte.
        let same = self.continuations.drafts.iter().find_map(|(slot, kept)| {
            kept.as_ref().filter(|k| (k.provider, &k.conversation_id, &k.profile) == (link.provider, &link.conversation_id, &link.profile)).map(|_| *slot)
        });
        let slot = match same {
            Some(slot) if self.rt.starting_drafts.values().any(|starting| *starting == slot) => {
                return Err(tr("This conversation is already being continued.", "La reprise de cette conversation est déjà en cours.").into());
            }
            Some(slot) => slot,
            None => self.free_draft(cx).ok_or_else(|| crate::persist::imports::NewDraftRefusal::NoFreeDraft.label().to_owned())?,
        };
        local_store(cx).put(StoreName::Continuations, slot.key(), &serde_json::json!(link)).map_err(|_| storage_failure())?;
        let project = link.project.clone();
        self.continuations.drafts.insert(slot, Some(link));
        self.changed(cx);
        Ok((slot, project))
    }

    pub(super) fn load_continuations(&mut self, cx: &mut Context<Self>) {
        if self.continuations.loaded {
            return;
        }
        // Table illisible : relue à la prochaine connexion, sans rien effacer.
        let Ok(table) = local_store(cx).read(StoreName::Continuations) else { return };
        self.continuations.loaded = true;
        for slot in DraftSlot::ALL {
            let kept = table.entries.iter().find(|(key, _)| key == slot.key()).map(|(_, raw)| serde_json::from_value(raw.clone()).ok());
            let kept = if table.broken.iter().any(|key| key == slot.key()) { Some(None) } else { kept };
            if let Some(link) = kept {
                self.continuations.drafts.entry(slot).or_insert(link);
            }
        }
    }

    pub fn has_continuation(&self, slot: DraftSlot) -> bool {
        self.continuations.drafts.contains_key(&slot)
    }

    pub fn continuation(&self, slot: DraftSlot) -> Option<&Continuation> {
        self.continuations.drafts.get(&slot)?.as_ref()
    }

    /// Les volets que les extraits importés ne prennent pas.
    pub fn reserved_draft_slots(&self) -> Vec<DraftSlot> {
        let mut slots = self.starting_draft_slots();
        slots.extend(self.continuations.drafts.keys());
        slots.sort();
        slots.dedup();
        slots
    }

    /// Le brouillon redevient ordinaire et garde son texte. Refusé pendant son départ.
    pub fn cancel_continuation(&mut self, slot: DraftSlot, cx: &mut Context<Self>) -> Result<(), String> {
        if self.rt.starting_drafts.values().any(|starting| *starting == slot) {
            return Err(draft_only());
        }
        self.forget_continuation(slot, cx)
    }

    fn forget_continuation(&mut self, slot: DraftSlot, cx: &mut Context<Self>) -> Result<(), String> {
        local_store(cx).delete(StoreName::Continuations, slot.key()).map_err(|_| storage_failure())?;
        self.continuations.drafts.remove(&slot);
        self.changed(cx);
        Ok(())
    }

    /// La session a repris la conversation : son brouillon est libre.
    pub(super) fn continued(&mut self, slot: Option<DraftSlot>, cx: &mut Context<Self>) {
        if let Some(slot) = slot.filter(|slot| self.has_continuation(*slot))
            && let Err(error) = self.forget_continuation(slot, cx)
        {
            Self::fail(cx, error);
        }
    }

    /// Pourquoi ce départ ne peut pas reprendre la conversation ; `None` : l'hôte en juge.
    pub(super) fn continuation_refusal(&self, link: &Continuation, engine: &str, repo: Option<&str>) -> Option<String> {
        if let Err(refusal) = self.native_import_offer(link.provider) {
            return Some(refusal.label().into());
        }
        if link.profile != self.draft_profile() {
            return Some(tr(
                "This draft continues a conversation on another host or profile. Go back to it, or cancel the continuation.",
                "Ce brouillon poursuit une conversation sur un autre hôte ou profil. Reviens-y, ou annule la reprise.",
            ).into());
        }
        if same_engine(engine) != link.provider.key() {
            let provider = link.provider.label();
            return Some(inser_core::tr_format!(
                "This conversation continues with {provider} only.",
                "Cette conversation se poursuit seulement avec {provider}."
            ));
        }
        (repo.map(folder_key) != Some(folder_key(&link.project))).then(|| NativeImportRefusal::OtherProject.label().into())
    }

    pub(super) fn import_start(&self, call: StartCall, link: &Continuation, npm_registry: bool, measure: bool) -> ImportStart {
        let import = NativeImport {
            provider: link.provider,
            external_id: link.conversation_id.clone(),
            revision: link.revision.clone(),
            account_binding: Some(link.account_binding.clone()),
        };
        if self.is_bash() { ImportStart::bash(call, import, npm_registry, measure) } else { ImportStart::kernel(call, import) }
    }

    /// Le refus de l'hôte, avec la session qui poursuit déjà la conversation.
    pub(super) fn import_refused(&self, refused: &NativeImportRefused) -> String {
        let label = refused.code.label();
        match refused.task_id.as_deref().filter(|_| refused.code == NativeImportRefusal::AlreadyAdopted) {
            Some(id) => {
                let title = self.title_of(id);
                inser_core::tr_format!("{label} Open “{title}”. Your draft is kept.", "{label} Ouvre « {title} ». Ton brouillon est gardé.")
            }
            None => inser_core::tr_format!("{label} Your draft is kept.", "{label} Ton brouillon est gardé."),
        }
    }
}
