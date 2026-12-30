//! Les clés des services de la voix (DEV-INS-309), dans le trousseau du Mac. Le harness garde de
//! même celles des fournisseurs, mais ne les rend jamais : Inser ne pourrait pas s'en servir.
//!
//! La clé appartient à Inser seul : un autre programme qui la demande, agent compris, fait
//! apparaître la question de macOS. L'outil `security` l'aurait rendue à tous sans rien dire.
use std::path::PathBuf;

use inser_agents_ui::thread::dictation::Vault;
use inser_voice::secret::Secret;
use inser_voice::service::Service;
use security_framework::base::Error;
use security_framework::item::{ItemClass, ItemSearchOptions, Limit};
use security_framework::os::macos::keychain::SecKeychain;

const SERVICE: &str = "Inser Voice";
const NOT_FOUND: i32 = -25_300;
const DUPLICATE: i32 = -25_299;

pub struct Keychain {
    /// Un profil d'essai ne voit pas les clés du vrai, et ne les remplace pas.
    profile: Option<PathBuf>,
    /// `None` : celui de la session.
    #[cfg_attr(not(test), allow(dead_code))]
    file: Option<PathBuf>,
}

impl Keychain {
    pub fn new(profile: Option<PathBuf>) -> Self { Self { profile, file: None } }

    fn account(&self, service: Service) -> String {
        match &self.profile { Some(dir) => format!("{} ({})", service.id(), dir.display()), None => service.id().to_owned() }
    }

    fn open(&self) -> Result<SecKeychain, Error> { match &self.file { Some(path) => SecKeychain::open(path), None => SecKeychain::default() } }

    fn item(&self, service: Service) -> Result<ItemSearchOptions, Error> {
        let mut item = ItemSearchOptions::new();
        item.class(ItemClass::generic_password()).service(SERVICE).account(&self.account(service)).keychains(&[self.open()?]);
        Ok(item)
    }
}

/// Le message de macOS, qui ne cite jamais la valeur.
fn said(e: Error) -> String { e.message().unwrap_or_else(|| e.code().to_string()) }

impl Vault for Keychain {
    fn holds(&self, service: Service) -> bool {
        // Les attributs seulement : lire la valeur pourrait poser une question.
        self.item(service).is_ok_and(|mut item| item.load_attributes(true).limit(Limit::Max(1)).search().is_ok_and(|found| !found.is_empty()))
    }

    fn read(&self, service: Service) -> Result<Option<Secret>, String> {
        match self.open().and_then(|k| k.find_generic_password(SERVICE, &self.account(service))) {
            Ok((value, _)) => Ok(std::str::from_utf8(value.as_ref()).ok().and_then(Secret::parse)),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(said(e)),
        }
    }

    fn keep(&self, service: Service, key: &Secret) -> Result<(), String> {
        let add = || self.open().and_then(|k| k.add_generic_password(SERVICE, &self.account(service), key.expose().as_bytes()));
        match add() {
            // Remplacer sans lire l'ancienne : une version d'Inser signée autrement n'y a pas droit.
            Err(e) if e.code() == DUPLICATE => {
                self.forget(service)?;
                add().map_err(said)
            }
            done => done.map_err(said),
        }
    }

    fn forget(&self, service: Service) -> Result<(), String> {
        match self.item(service).and_then(|item| item.delete()) {
            Err(e) if e.code() != NOT_FOUND => Err(said(e)),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use security_framework::os::macos::keychain::CreateOptions;

    use super::*;

    /// Avec un vrai trousseau, mais à part. En créer un l'ajoute à la liste de la session, qui se
    /// lit sous `HOME` : cet essai ne tourne que si `INSER_KEYCHAIN_TEST` nomme un faux dossier
    /// personnel, qui est aussi `HOME`. Aucune question de macOS n'y est permise.
    #[test]
    fn dev_ins_309_une_cle_se_range_se_remplace_et_s_oublie() {
        let Some(home) = std::env::var_os("INSER_KEYCHAIN_TEST").map(PathBuf::from) else { return };
        assert_eq!(std::env::var_os("HOME").map(PathBuf::from), Some(home.clone()));
        std::fs::create_dir_all(home.join("Library/Preferences")).unwrap();
        let _quiet = SecKeychain::disable_user_interaction().unwrap();
        let file = home.join("essai.keychain-db");
        CreateOptions::new().password("essai").create(&file).unwrap();
        let real = Keychain { profile: None, file: Some(file.clone()) };
        let trial = Keychain { profile: Some("/tmp/essai".into()), file: Some(file) };
        let key = |s: &str| Secret::parse(s).unwrap();
        assert!(!real.holds(Service::Openai) && real.read(Service::Openai) == Ok(None) && real.forget(Service::Openai).is_ok());
        real.keep(Service::Openai, &key("premiere")).unwrap();
        real.keep(Service::Openai, &key("seconde")).unwrap();
        assert_eq!((real.holds(Service::Openai), real.read(Service::Openai)), (true, Ok(Some(key("seconde")))));
        assert!(!real.holds(Service::Xai) && !trial.holds(Service::Openai), "ni un autre service, ni un autre profil");
        trial.keep(Service::Openai, &key("essai")).unwrap();
        real.forget(Service::Openai).unwrap();
        assert_eq!((real.holds(Service::Openai), trial.read(Service::Openai)), (false, Ok(Some(key("essai")))));
    }
}
