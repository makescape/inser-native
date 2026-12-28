//! macOS · GPUI installe le délégué des clics et retire les avis. Son chemin d'envoi
//! demande l'autorisation au premier avis et ne rend pas le résultat du dépôt.
use std::ptr::NonNull;
use std::sync::Mutex;
use std::time::Duration;

use block2::RcBlock;
use futures::channel::oneshot;
use futures::future::{Either, select};
use gpui_kit::{App, BackgroundExecutor, SystemNotification, Task};
use inser_agents::attention::NotifyPermission;
use objc2::rc::autoreleasepool;
use objc2::runtime::Bool;
use objc2_foundation::{NSBundle, NSError, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent,
    UNNotificationRequest, UNNotificationSettings, UNUserNotificationCenter,
};

fn user_bundle(identifier: Option<&str>, path: &str) -> bool {
    identifier == Some("dev.inser.app") && path.ends_with(".app")
}

pub(super) fn available() -> bool {
    // UserNotifications peut interrompre le processus hors d'un bundle d'application.
    // Ne pas même installer le délégué GPUI dans ce cas.
    if cfg!(any(test, debug_assertions, feature = "local-preview")) {
        return false;
    }
    let bundle = NSBundle::mainBundle();
    user_bundle(
        bundle.bundleIdentifier().map(|id| id.to_string()).as_deref(),
        &bundle.bundlePath().to_string(),
    )
}

fn permission(status: UNAuthorizationStatus) -> NotifyPermission {
    match status {
        UNAuthorizationStatus::NotDetermined => NotifyPermission::NotDetermined,
        UNAuthorizationStatus::Denied => NotifyPermission::Denied,
        UNAuthorizationStatus::Authorized
        | UNAuthorizationStatus::Provisional
        | UNAuthorizationStatus::Ephemeral => NotifyPermission::Granted,
        _ => NotifyPermission::Unavailable,
    }
}

// Le système appelle le bloc sur une file arbitraire. Seule la valeur Rust traverse
// cette frontière, jamais le contexte GPUI ou un objet prêté par macOS.
struct Reply<T>(Mutex<Option<oneshot::Sender<T>>>);

impl<T> Reply<T> {
    fn send(&self, value: T) {
        if let Ok(mut slot) = self.0.lock()
            && let Some(sender) = slot.take()
        {
            let _ = sender.send(value);
        }
    }
}

async fn response<T: Send + Unpin + 'static>(
    executor: &BackgroundExecutor,
    seconds: u64,
    request: impl FnOnce(Reply<T>) + Send + 'static,
) -> Option<T> {
    // Même l'inscription du bloc peut attendre le service macOS. Ne jamais bloquer GPUI.
    let wait = executor.spawn(async move {
        let (sender, receiver) = oneshot::channel();
        autoreleasepool(|_| request(Reply(Mutex::new(Some(sender)))));
        receiver.await.ok()
    });
    match select(wait, executor.timer(Duration::from_secs(seconds))).await {
        Either::Left((result, _)) => result,
        Either::Right(_) => None,
    }
}

async fn read(executor: &BackgroundExecutor) -> NotifyPermission {
    response(executor, 5, |reply| {
        let block = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
            // SAFETY: macOS garantit la validité des réglages pendant cet appel.
            reply.send(permission(unsafe { settings.as_ref() }.authorizationStatus()));
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .getNotificationSettingsWithCompletionHandler(&block);
    }).await.unwrap_or(NotifyPermission::Unavailable)
}

pub(super) fn check(user_enabled: bool, cx: &App) -> Task<NotifyPermission> {
    let executor = cx.background_executor().clone();
    cx.background_executor().spawn(async move {
        let status = read(&executor).await;
        if !user_enabled || status != NotifyPermission::NotDetermined {
            return status;
        }
        // Uniquement après le clic d'activation dans les réglages du profil.
        // La réponse n'est pas une autorisation durable. Relire le réglage effectif.
        response(&executor, 120, |reply| {
            let block = RcBlock::new(move |_: Bool, _: *mut NSError| reply.send(()));
            UNUserNotificationCenter::currentNotificationCenter()
                .requestAuthorizationWithOptions_completionHandler(
                    UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
                    &block,
                );
        }).await;
        read(&executor).await
    })
}

pub(super) fn deliver(message: SystemNotification, cx: &App) -> Task<bool> {
    let executor = cx.background_executor().clone();
    cx.background_executor().spawn(async move {
        response(&executor, 5, move |reply| {
            let content = UNMutableNotificationContent::new();
            content.setTitle(&NSString::from_str(&message.title));
            content.setBody(&NSString::from_str(&message.body));
            let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
                &NSString::from_str(&message.tag), &content, None,
            );
            let block = RcBlock::new(move |error: *mut NSError| reply.send(error.is_null()));
            UNUserNotificationCenter::currentNotificationCenter()
                .addNotificationRequest_withCompletionHandler(&request, Some(&block));
        }).await.unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aucune_initialisation_hors_application_utilisateur() {
        assert!(!available());
        assert!(!user_bundle(None, "inser"));
        assert!(!user_bundle(Some("dev.inser.app"), "inser"));
        assert!(!user_bundle(Some("dev.inser.preview"), "Inser.app"));
        assert!(user_bundle(Some("dev.inser.app"), "Inser.app"));
    }

    #[test]
    fn statuts_natifs_sans_consulter_le_centre() {
        for (status, expected) in [
            (UNAuthorizationStatus::NotDetermined, NotifyPermission::NotDetermined),
            (UNAuthorizationStatus::Denied, NotifyPermission::Denied),
            (UNAuthorizationStatus::Authorized, NotifyPermission::Granted),
            (UNAuthorizationStatus::Provisional, NotifyPermission::Granted),
            (UNAuthorizationStatus::Ephemeral, NotifyPermission::Granted),
            (UNAuthorizationStatus(99), NotifyPermission::Unavailable),
        ] {
            assert_eq!(permission(status), expected);
        }
    }
}
