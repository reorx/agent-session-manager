//! Whether the user allows the app's notifications.
//!
//! GPUI posts the notifications and takes the clicks (`App::show_system_notification`), but it
//! says nothing of the permission. This asks for it ahead of the first notification, so the
//! first one is not lost while the question is on screen, and reads it back to tell the user
//! when notifications are off. It never sets a delegate on the notification center: that is
//! GPUI's, and two would lose clicks.
//!
//! Both calls need a real app bundle: `UNUserNotificationCenter` aborts the process without one
//! (a bare debug binary), so both return at once when the process has no bundle identifier.

use async_channel::Sender;
use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_foundation::{NSBundle, NSError};
use objc2_user_notifications::{UNAuthorizationOptions, UNAuthorizationStatus, UNNotificationSettings, UNUserNotificationCenter};
use std::ptr::NonNull;

/// The identifier of the running app bundle; `None` for a bare binary (`make dev`).
pub fn bundle_id() -> Option<String> {
    NSBundle::mainBundle().bundleIdentifier().map(|id| id.to_string())
}

/// Shows the system's question once (macOS asks only the first time); later calls just return
/// the answer it has.
pub fn request() {
    if bundle_id().is_none() {
        return;
    }
    let completion = RcBlock::new(|granted: Bool, error: *mut NSError| {
        // SAFETY: when non-null, `error` is a valid NSError for the call.
        if let Some(error) = unsafe { error.as_ref() } {
            eprintln!("notifications: authorization failed: {}", error.localizedDescription());
        } else {
            println!("notifications: authorization {}", if granted.as_bool() { "granted" } else { "denied" });
        }
    });
    UNUserNotificationCenter::currentNotificationCenter().requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound, &completion);
}

/// Asks what the user chose; the answer (`true` when notifications are denied) comes on `tx`
/// from a system thread. Without a bundle nothing is sent.
pub fn query(tx: Sender<bool>) {
    if bundle_id().is_none() {
        return;
    }
    let completion = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
        // SAFETY: the settings object is valid for the duration of the callback.
        let status = unsafe { settings.as_ref() }.authorizationStatus();
        let _ = tx.try_send(status == UNAuthorizationStatus::Denied);
    });
    UNUserNotificationCenter::currentNotificationCenter().getNotificationSettingsWithCompletionHandler(&completion);
}
