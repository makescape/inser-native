//! US15 · AC-15.3 · Le journal durable des créations de brouillon, propre au profil connecté.
//! Une clé par couple de branches (`inser.agents.prDraft.<profil>.<empreinte>`), écrite sur disque
//! avant l'envoi, sous un verrou exclusif entre fenêtres et processus, libéré à la fermeture.

use gpui_kit::App;
use inser_core::i18n::tr;
use inser_core::session_panel::publication::draft::{DraftJournal, JournalLock, LockError};

use crate::persist::{Storage, storage};
use crate::store::AgentsStore;

/// Le journal d'un profil prouvé.
#[derive(Clone, Debug)]
pub struct ProfileJournal {
    storage: Storage,
    profile: String,
}

impl ProfileJournal {
    /// `None` : profil inconnu, rien ne sera envoyé.
    pub fn new(storage: Storage, profile: Option<String>) -> Option<Self> {
        let profile = profile.map(|p| p.trim().to_string()).filter(|p| !p.is_empty())?;
        Some(Self { storage, profile })
    }

    fn key(&self, key: &str) -> String {
        format!("inser.agents.prDraft.{}.{key}", self.profile)
    }
}

impl DraftJournal for ProfileJournal {
    /// Verrou de fichier non bloquant, libéré à la fermeture ou à la mort du processus ; sans
    /// dossier de données, rien n'est durable : refusé.
    fn lock(&self, key: &str) -> Result<JournalLock, LockError> {
        match self.storage.guard(&self.key(key)) {
            Ok(Some(file)) => Ok(JournalLock::new(file)),
            Ok(None) => Err(LockError::Unavailable(
                tr(
                    "This profile has no durable storage. Nothing was sent.",
                    "Ce profil n’a pas de stockage durable. Rien n’est parti.",
                )
                .into(),
            )),
            // Verrou tenu ailleurs (ou fichier de verrou inaccessible) : rien ne part.
            Err(_) => Err(LockError::Busy),
        }
    }

    fn load(&self, key: &str) -> Result<Option<String>, String> {
        self.storage.try_get(&self.key(key))
    }

    /// Sur disque (fichier synchronisé, renommage, dossier synchronisé) avant de rendre la main.
    fn save(&self, key: &str, text: &str) -> Result<(), String> {
        let value: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        self.storage.set_durable(&self.key(key), &value)
    }
}

/// Le journal du profil connecté de `store` ; `None` tant que le profil n'est pas annoncé.
pub fn profile_journal(store: &AgentsStore, cx: &App) -> Option<ProfileJournal> {
    ProfileJournal::new(storage(cx), store.connected_profile().map(|_| store.draft_profile()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sans_profil_prouve_aucun_journal() {
        assert!(ProfileJournal::new(Storage::memory(), None).is_none());
        assert!(ProfileJournal::new(Storage::memory(), Some("  ".into())).is_none());
    }

    #[test]
    fn le_journal_est_durable_exclusif_et_propre_au_profil() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::dir(dir.path().join("agents"));
        let a = ProfileJournal::new(storage.clone(), Some("kernel-aaaa".into())).unwrap();
        let b = ProfileJournal::new(storage.clone(), Some("kernel-bbbb".into())).unwrap();
        let held = a.lock("0123456789abcdef").expect("verrou");
        // Une autre fenêtre du même profil : refusée tant que le verrou est tenu.
        assert!(matches!(a.clone().lock("0123456789abcdef"), Err(LockError::Busy)));
        // Un autre couple, un autre profil : indépendants.
        assert!(a.lock("fedcba9876543210").is_ok());
        assert!(b.lock("0123456789abcdef").is_ok());
        a.save("0123456789abcdef", r#"{"version":1,"state":"sending"}"#).unwrap();
        assert!(dir.path().join("agents/inser.agents.prDraft.kernel-aaaa.0123456789abcdef.json").exists());
        drop(held);
        assert!(a.lock("0123456789abcdef").is_ok());
        // Relu après « redémarrage » : un nouveau stockage sur le même dossier.
        let again = ProfileJournal::new(Storage::dir(dir.path().join("agents")), Some("kernel-aaaa".into())).unwrap();
        let text = again.load("0123456789abcdef").unwrap().expect("relu");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&text).unwrap(), serde_json::json!({"version": 1, "state": "sending"}));
        assert_eq!(b.load("0123456789abcdef").unwrap(), None);
        // Un texte qui n'est pas du JSON n'est jamais écrit.
        assert!(a.save("0123456789abcdef", "{").is_err());
    }

    /// Sans dossier de données, rien n'est durable : aucun verrou, donc aucun envoi.
    #[test]
    fn un_stockage_en_memoire_n_est_pas_un_journal_durable() {
        let j = ProfileJournal::new(Storage::memory(), Some("kernel-aaaa".into())).unwrap();
        assert!(matches!(j.lock("0123456789abcdef"), Err(LockError::Unavailable(_))));
    }
}
