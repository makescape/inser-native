//! Brancher les événements GPUI une fois, indépendamment du nombre de fenêtres.
use gpui_kit::App;
use inser_agents::attention;

#[cfg(all(target_os = "macos", not(feature = "automation")))]
mod macos;

#[cfg(not(feature = "automation"))]
struct Desktop;

#[cfg(not(feature = "automation"))]
impl attention::SystemNotifier for Desktop {
    fn permission(&self) -> attention::NotifyPermission {
        if cfg!(target_os = "macos") {
            attention::NotifyPermission::Checking
        } else {
            attention::NotifyPermission::Managed
        }
    }

    #[cfg(target_os = "macos")]
    fn check(&self, user_enabled: bool, cx: &App) -> Option<gpui_kit::Task<attention::NotifyPermission>> {
        Some(macos::check(user_enabled, cx))
    }

    fn deliver(&self, alert: &attention::SystemAlert, cx: &App) -> Result<Option<gpui_kit::Task<bool>>, String> {
        #[cfg(target_os = "macos")]
        {
            Ok(Some(macos::deliver(payload(alert), cx)))
        }
        #[cfg(not(target_os = "macos"))]
        {
            cx.show_system_notification(payload(alert));
            Ok(None)
        }
    }

    fn withdraw(&self, key: &str, cx: &App) {
        cx.dismiss_system_notification(&attention::alert_tag(key)).detach();
    }
}

#[cfg(any(not(feature = "automation"), test))]
fn payload(alert: &attention::SystemAlert) -> gpui_kit::SystemNotification {
    gpui_kit::SystemNotification {
        tag: attention::alert_tag(&alert.key).into(),
        title: alert.title.clone().into(),
        body: alert.body.clone().into(),
        actions: Vec::new(),
    }
}

pub(super) fn init(cx: &mut App) {
    cx.on_system_wake(attention::system_woke).detach();
    let mock = std::env::var("INSER_HARNESS").as_deref() == Ok("mock");
    #[cfg(feature = "automation")]
    if mock {
        use attention::{NotifyPermission, RecordingNotifier};
        let permission = match std::env::var("INSER_MOCK_ATTENTION").as_deref() {
            Ok("us36") => NotifyPermission::Granted,
            Ok("denied") => NotifyPermission::Denied,
            _ => return,
        };
        attention::set_system_notifier(cx, std::rc::Rc::new(RecordingNotifier::new(permission)));
    }
    #[cfg(not(feature = "automation"))]
    if !mock && std::env::var_os("MCP_APP_DESKTOP_BRIDGE_PORT").is_none()
        && std::env::var_os("INSER_E2E_ROOT").is_none()
    {
        #[cfg(target_os = "macos")]
        if !macos::available() {
            return;
        }
        // Installe le délégué avant toute remise, même sur lancement par clic.
        cx.on_system_notification_response(|response, cx| {
            if response.action_id.is_some() {
                return;
            }
            let store = attention::AttentionStore::global(cx);
            store.update(cx, |a, cx| a.activate_tag(&response.tag, cx));
        });
        attention::set_system_notifier(cx, std::rc::Rc::new(Desktop));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn attention_aucune_commande_ni_identifiant_prive_dans_l_avis() {
        let alert = attention::SystemAlert {
            key: "fil-prive-123".into(),
            title: "Inser".into(),
            body: "Une tâche arrive à échéance".into(),
            urgent: true,
        };
        let msg = payload(&alert);
        assert!(msg.actions.is_empty());
        assert_eq!(msg.tag.len(), 73);
        assert!(!msg.tag.contains("prive"));
        assert_eq!(msg.tag, payload(&alert).tag);
        assert_eq!(msg.body.as_ref(), alert.body);
    }
}
