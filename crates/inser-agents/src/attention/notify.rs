//! US36 · Le transport des avis système, injectable. Par défaut inerte : sans branchement natif
//! (posé par `inser-app`) ou si la permission est refusée, aucun avis ne quitte l'application et le
//! Board reste la référence. Le double [`RecordingNotifier`] ne fait que noter, en mémoire.

use std::cell::{Cell, RefCell};

use super::model::SystemAlert;

/// La permission du système pour les avis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NotifyPermission {
    Checking,
    NotDetermined,
    Granted,
    /// GPUI remet la notification au système, qui peut refuser son affichage.
    Managed,
    Denied,
    /// Aucun transport branché, ou plateforme sans avis.
    Unavailable,
}

impl NotifyPermission {
    pub fn can_submit(self) -> bool {
        matches!(self, Self::Granted | Self::Managed)
    }

    pub fn label(self) -> &'static str {
        use inser_core::i18n::tr;
        match self {
            Self::Checking => tr("Checking permission…", "Vérification de l’autorisation…"),
            Self::NotDetermined => tr(
                "Turn on system notifications to request permission",
                "Active les avis système pour demander l’autorisation",
            ),
            Self::Managed => tr(
                "Delivery depends on system settings",
                "L’affichage dépend des réglages du système",
            ),
            Self::Granted => tr("Allowed by the system", "Avis autorisés par le système"),
            Self::Denied => tr("Blocked by the system", "Avis refusés par le système"),
            Self::Unavailable => tr(
                "Not available on this installation",
                "Avis indisponibles sur cette installation",
            ),
        }
    }
}

/// Le transport des avis système. L'activation d'un avis revient par
/// [`super::activate_alert`] avec [`SystemAlert::key`] ; le transport ne décide jamais.
pub trait SystemNotifier {
    fn permission(&self) -> NotifyPermission;
    /// Lecture différée si nécessaire. Seule l'activation explicite depuis le Board
    /// peut proposer une première autorisation.
    fn check(&self, _user_enabled: bool, _: &gpui_kit::App) -> Option<gpui_kit::Task<NotifyPermission>> {
        None
    }
    /// None si accepté immédiatement, sinon la réponse du transport. Aucun nouvel essai.
    fn deliver(&self, alert: &SystemAlert, _: &gpui_kit::App) -> Result<Option<gpui_kit::Task<bool>>, String>;
    /// Retire un avis devenu caduc (demande traitée ailleurs, élément résolu).
    fn withdraw(&self, key: &str, _: &gpui_kit::App);
}

/// Aucun transport : rien ne part.
#[derive(Debug, Default, Clone, Copy)]
pub struct InertNotifier;

impl SystemNotifier for InertNotifier {
    fn permission(&self) -> NotifyPermission {
        NotifyPermission::Unavailable
    }

    fn deliver(&self, _: &SystemAlert, _: &gpui_kit::App) -> Result<Option<gpui_kit::Task<bool>>, String> {
        Err("no system notifier".into())
    }

    fn withdraw(&self, _: &str, _: &gpui_kit::App) {}
}

/// Double de recette : note les avis remis et retirés, sans rien envoyer au système.
#[derive(Debug)]
pub struct RecordingNotifier {
    permission: Cell<NotifyPermission>,
    delivered: RefCell<Vec<SystemAlert>>,
    withdrawn: RefCell<Vec<String>>,
}

impl RecordingNotifier {
    pub fn new(permission: NotifyPermission) -> Self {
        Self {
            permission: Cell::new(permission),
            delivered: RefCell::default(),
            withdrawn: RefCell::default(),
        }
    }

    pub fn set_permission(&self, permission: NotifyPermission) {
        self.permission.set(permission);
    }

    pub fn delivered(&self) -> Vec<SystemAlert> {
        self.delivered.borrow().clone()
    }

    pub fn withdrawn(&self) -> Vec<String> {
        self.withdrawn.borrow().clone()
    }
}

impl SystemNotifier for RecordingNotifier {
    fn permission(&self) -> NotifyPermission {
        self.permission.get()
    }

    fn deliver(&self, alert: &SystemAlert, _: &gpui_kit::App) -> Result<Option<gpui_kit::Task<bool>>, String> {
        if !self.permission.get().can_submit() {
            return Err("denied".into());
        }
        self.delivered.borrow_mut().push(alert.clone());
        Ok(None)
    }

    fn withdraw(&self, key: &str, _: &gpui_kit::App) {
        self.withdrawn.borrow_mut().push(key.to_string());
    }
}

/// Aucun identifiant de fil, de profil ou de demande n’est transmis au système.
pub fn alert_tag(key: &str) -> String {
    format!("inser-v1-{}", crate::compose::excerpts::digest(key))
}
