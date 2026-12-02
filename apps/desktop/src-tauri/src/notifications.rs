//! Native thread notifications whose clicks reach the webview.
//!
//! `tauri-plugin-notification` cannot report clicks on desktop, so on macOS thread
//! notifications are posted through `UNUserNotificationCenter` instead. A delegate receives the
//! click, brings the main window forward and emits [`NOTIFICATION_CLICKED_EVENT`] so the webview
//! can open the thread. `UNUserNotificationCenter` only works for a process inside a `.app`
//! bundle; anywhere else (`cargo run`, `tauri dev`) [`show_thread_notification`] answers `false`
//! and the webview falls back to the plugin. Windows and Linux always answer `false`: their
//! plugin path cannot report clicks.

use serde::{Deserialize, Serialize};

/// Event emitted to the webview when the user clicks a notification posted by this module.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const NOTIFICATION_CLICKED_EVENT: &str = "kingscode://notification-clicked";

/// `userInfo` keys carried by every notification, read back when it is clicked.
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const USER_INFO_TAG: &str = "tag";
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const USER_INFO_THREAD_ID: &str = "threadId";
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const USER_INFO_ENVIRONMENT_ID: &str = "environmentId";

/// Arguments of the `show_thread_notification` command. Only macOS reads every field.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadNotificationInput {
    pub title: String,
    pub body: String,
    pub thread_id: String,
    pub environment_id: Option<String>,
    /// The webview's own notification tag; echoed back on click so it finds the notification.
    pub tag: Option<String>,
}

/// Payload of [`NOTIFICATION_CLICKED_EVENT`].
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NotificationClick {
    pub thread_id: String,
    pub environment_id: Option<String>,
    pub tag: Option<String>,
}

/// Native identifier of a thread's notification: showing another one for the same thread
/// replaces it, and `close_thread_notification` removes it.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub fn notification_identifier(thread_id: &str, environment_id: Option<&str>) -> String {
    let environment = match environment_id {
        Some(environment) => environment,
        None => "",
    };
    format!("kingscode.thread:{environment}:{thread_id}")
}

/// Rebuilds a click from the `userInfo` strings of a notification; `None` when it has no thread.
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn click_from_user_info(
    thread_id: Option<String>,
    environment_id: Option<String>,
    tag: Option<String>,
) -> Option<NotificationClick> {
    let Some(thread_id) = thread_id.filter(|value| !value.is_empty()) else {
        return None;
    };
    Some(NotificationClick {
        thread_id,
        environment_id: environment_id.filter(|value| !value.is_empty()),
        tag: tag.filter(|value| !value.is_empty()),
    })
}

/// Rejects notifications the OS would drop or that could not be routed back on click.
fn validate_input(input: &ThreadNotificationInput) -> Result<(), String> {
    if input.thread_id.trim().is_empty() {
        return Err("A thread notification needs a thread id.".to_string());
    }
    if input.title.trim().is_empty() {
        return Err("A thread notification needs a title.".to_string());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
mod imp {
    use std::sync::Arc;

    use block2::{DynBlock, RcBlock};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
    use objc2_foundation::{NSBundle, NSDictionary, NSError, NSString};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotification,
        UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
        UNUserNotificationCenter, UNUserNotificationCenterDelegate,
    };
    use parking_lot::Mutex;
    use tauri::{Emitter, Manager};
    use tokio::sync::oneshot;

    use super::{
        NOTIFICATION_CLICKED_EVENT, NotificationClick, ThreadNotificationInput,
        USER_INFO_ENVIRONMENT_ID, USER_INFO_TAG, USER_INFO_THREAD_ID, click_from_user_info,
        notification_identifier, validate_input,
    };

    struct DelegateIvars {
        app: tauri::AppHandle,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "KingsCodeNotificationDelegate"]
        #[ivars = DelegateIvars]
        struct NotificationDelegate;

        unsafe impl NSObjectProtocol for NotificationDelegate {}

        unsafe impl UNUserNotificationCenterDelegate for NotificationDelegate {
            // Without this the system hides notifications while the app is active; the webview
            // only posts one when its window is not focused, so showing it is always wanted.
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: &UNUserNotificationCenter,
                _notification: &UNNotification,
                completion_handler: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
            ) {
                completion_handler.call((UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::List,));
            }

            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive(
                &self,
                _center: &UNUserNotificationCenter,
                response: &UNNotificationResponse,
                completion_handler: &DynBlock<dyn Fn()>,
            ) {
                let user_info = response.notification().request().content().userInfo();
                let click = click_from_user_info(
                    user_info_string(&user_info, USER_INFO_THREAD_ID),
                    user_info_string(&user_info, USER_INFO_ENVIRONMENT_ID),
                    user_info_string(&user_info, USER_INFO_TAG),
                );
                if let Some(click) = click {
                    handle_click(&self.ivars().app, click);
                }
                completion_handler.call(());
            }
        }
    );

    // The delegate only holds an `AppHandle` (Send + Sync) and is read by the system on its own
    // threads, so sharing it is sound.
    unsafe impl Send for NotificationDelegate {}
    unsafe impl Sync for NotificationDelegate {}

    impl NotificationDelegate {
        fn new(app: tauri::AppHandle) -> Retained<Self> {
            let this = Self::alloc().set_ivars(DelegateIvars { app });
            unsafe { msg_send![super(this), init] }
        }
    }

    /// Keeps the delegate alive: `UNUserNotificationCenter` only holds it weakly.
    struct DelegateHolder {
        _delegate: Retained<NotificationDelegate>,
    }

    fn user_info_string(
        user_info: &NSDictionary<AnyObject, AnyObject>,
        key: &str,
    ) -> Option<String> {
        let key = NSString::from_str(key);
        let Some(value) = user_info.objectForKey(&key) else {
            return None;
        };
        let Some(value) = value.downcast_ref::<NSString>() else {
            return None;
        };
        Some(value.to_string())
    }

    /// Brings the main window forward and tells the main webview which thread was clicked.
    fn handle_click(app: &tauri::AppHandle, click: NotificationClick) {
        if let Some(window) = app.get_window("main") {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        }
        let _ = app.emit_to(
            tauri::EventTarget::webview("main"),
            NOTIFICATION_CLICKED_EVENT,
            click,
        );
    }

    /// Whether this process runs from a `.app` bundle, which `UNUserNotificationCenter` requires.
    pub fn is_bundled() -> bool {
        NSBundle::mainBundle().bundleIdentifier().is_some()
    }

    /// Registers the click delegate. A no-op outside an app bundle.
    pub fn install(app: &tauri::AppHandle) {
        if !is_bundled() {
            tracing::info!("Not running from an app bundle; thread notifications use the plugin");
            return;
        }
        let delegate = NotificationDelegate::new(app.clone());
        UNUserNotificationCenter::currentNotificationCenter()
            .setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        app.manage(DelegateHolder {
            _delegate: delegate,
        });
    }

    /// Resolves once with whatever a completion handler reports.
    struct OneShot<T>(Mutex<Option<oneshot::Sender<T>>>);

    impl<T> OneShot<T> {
        fn channel() -> (Arc<Self>, oneshot::Receiver<T>) {
            let (sender, receiver) = oneshot::channel();
            (Arc::new(Self(Mutex::new(Some(sender)))), receiver)
        }

        fn send(&self, value: T) {
            if let Some(sender) = self.0.lock().take() {
                let _ = sender.send(value);
            }
        }
    }

    /// Asks for permission (a no-op after the first answer). Objective-C values stay inside this
    /// synchronous call so the awaiting future holds only the receiver.
    fn begin_authorization() -> oneshot::Receiver<Result<bool, String>> {
        let (slot, receiver) = OneShot::<Result<bool, String>>::channel();
        let handler = RcBlock::new(move |granted: Bool, error: *mut NSError| {
            if let Some(error) = unsafe { error.as_ref() } {
                slot.send(Err(error.localizedDescription().to_string()));
            } else {
                slot.send(Ok(granted.as_bool()));
            }
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .requestAuthorizationWithOptions_completionHandler(
                UNAuthorizationOptions::Alert | UNAuthorizationOptions::Badge,
                &handler,
            );
        receiver
    }

    fn begin_post(input: &ThreadNotificationInput) -> oneshot::Receiver<Result<(), String>> {
        let request = build_request(input);
        let (slot, receiver) = OneShot::<Result<(), String>>::channel();
        let handler = RcBlock::new(move |error: *mut NSError| {
            if let Some(error) = unsafe { error.as_ref() } {
                slot.send(Err(error.localizedDescription().to_string()));
            } else {
                slot.send(Ok(()));
            }
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .addNotificationRequest_withCompletionHandler(&request, Some(&handler));
        receiver
    }

    fn build_request(input: &ThreadNotificationInput) -> Retained<UNNotificationRequest> {
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&input.title));
        content.setBody(&NSString::from_str(&input.body));
        let identifier = notification_identifier(&input.thread_id, input.environment_id.as_deref());
        content.setThreadIdentifier(&NSString::from_str(&identifier));

        let mut keys: Vec<Retained<NSString>> = vec![NSString::from_str(USER_INFO_THREAD_ID)];
        let mut values: Vec<Retained<NSString>> = vec![NSString::from_str(&input.thread_id)];
        if let Some(environment_id) = &input.environment_id {
            keys.push(NSString::from_str(USER_INFO_ENVIRONMENT_ID));
            values.push(NSString::from_str(environment_id));
        }
        if let Some(tag) = &input.tag {
            keys.push(NSString::from_str(USER_INFO_TAG));
            values.push(NSString::from_str(tag));
        }
        let key_refs: Vec<&NSString> = keys.iter().map(|key| &**key).collect();
        let user_info: Retained<NSDictionary<NSString, AnyObject>> = {
            let object_refs: Vec<&AnyObject> = values
                .iter()
                .map(|value| {
                    let object: &AnyObject = value;
                    object
                })
                .collect();
            NSDictionary::from_slices(&key_refs, &object_refs)
        };
        // SAFETY: `NSDictionary<NSString, AnyObject>` is layout-identical to the
        // `NSDictionary<AnyObject, AnyObject>` the setter takes; keys stay strings.
        let user_info: &NSDictionary<AnyObject, AnyObject> = unsafe {
            &*(Retained::as_ptr(&user_info) as *const NSDictionary<AnyObject, AnyObject>)
        };
        unsafe { content.setUserInfo(user_info) };

        UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&identifier),
            &content,
            None,
        )
    }

    /// Posts the notification natively. `Ok(false)` means the caller should use the plugin.
    pub async fn show(input: ThreadNotificationInput) -> Result<bool, String> {
        if let Err(error) = validate_input(&input) {
            return Err(error);
        }
        if !is_bundled() {
            return Ok(false);
        }
        match begin_authorization().await {
            Ok(Ok(true)) => {}
            Ok(Ok(false)) => return Ok(false),
            Ok(Err(error)) => {
                tracing::warn!(%error, "Notification authorization failed; using the plugin");
                return Ok(false);
            }
            Err(_) => return Err("Notification authorization was never answered.".to_string()),
        }
        match begin_post(&input).await {
            Ok(Ok(())) => Ok(true),
            Ok(Err(error)) => {
                tracing::warn!(%error, "Could not post a native notification; using the plugin");
                Ok(false)
            }
            Err(_) => Err("Notification was never accepted.".to_string()),
        }
    }

    pub fn close(thread_id: &str, environment_id: Option<&str>) {
        if !is_bundled() {
            return;
        }
        let identifier = NSString::from_str(&notification_identifier(thread_id, environment_id));
        let identifiers = objc2_foundation::NSArray::from_slice(&[&*identifier]);
        UNUserNotificationCenter::currentNotificationCenter()
            .removeDeliveredNotificationsWithIdentifiers(&identifiers);
    }
}

/// Registers the click delegate; call once during app setup.
pub fn install(app: &tauri::AppHandle) {
    #[cfg(target_os = "macos")]
    imp::install(app);
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

/// Posts a thread notification that reports clicks. Resolves `false` when the platform or the
/// process cannot (not macOS, not running from an app bundle, permission denied); the webview
/// then shows the plugin notification instead.
#[tauri::command]
pub async fn show_thread_notification(input: ThreadNotificationInput) -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    {
        imp::show(input).await
    }
    #[cfg(not(target_os = "macos"))]
    {
        match validate_input(&input) {
            Ok(()) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// Removes a thread's delivered notification from Notification Center.
#[tauri::command]
pub fn close_thread_notification(thread_id: String, environment_id: Option<String>) {
    #[cfg(target_os = "macos")]
    imp::close(&thread_id, environment_id.as_deref());
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (thread_id, environment_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(thread_id: &str, title: &str) -> ThreadNotificationInput {
        ThreadNotificationInput {
            title: title.to_string(),
            body: "body".to_string(),
            thread_id: thread_id.to_string(),
            environment_id: None,
            tag: None,
        }
    }

    #[test]
    fn identifier_is_stable_per_environment_and_thread() {
        assert_eq!(
            notification_identifier("thread-1", Some("env-a")),
            "kingscode.thread:env-a:thread-1"
        );
        assert_eq!(
            notification_identifier("thread-1", None),
            "kingscode.thread::thread-1"
        );
        assert_ne!(
            notification_identifier("thread-1", Some("env-a")),
            notification_identifier("thread-1", Some("env-b"))
        );
    }

    #[test]
    fn click_requires_a_thread_and_drops_empty_optionals() {
        assert_eq!(click_from_user_info(None, None, None), None);
        assert_eq!(
            click_from_user_info(Some(String::new()), Some("env".into()), None),
            None
        );
        assert_eq!(
            click_from_user_info(Some("t".into()), Some(String::new()), Some("tag".into())),
            Some(NotificationClick {
                thread_id: "t".into(),
                environment_id: None,
                tag: Some("tag".into()),
            })
        );
    }

    #[test]
    fn validation_rejects_unroutable_notifications() {
        assert!(validate_input(&input("thread", "Done")).is_ok());
        assert!(validate_input(&input("  ", "Done")).is_err());
        assert!(validate_input(&input("thread", " ")).is_err());
    }

    #[test]
    fn click_payload_serializes_camel_case() {
        let json = serde_json::to_value(NotificationClick {
            thread_id: "t".into(),
            environment_id: Some("e".into()),
            tag: None,
        });
        assert_eq!(
            json.ok(),
            Some(serde_json::json!({ "threadId": "t", "environmentId": "e", "tag": null }))
        );
    }
}
