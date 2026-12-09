//! What GPUI does not tell about the app's notifications: whether the user allows them, and which
//! are still in the notification center.
//!
//! GPUI posts the notifications and takes the clicks (`App::show_system_notification`), but it
//! says nothing of the permission. This asks for it ahead of the first notification, so the
//! first one is not lost while the question is on screen, and reads it back to tell the user
//! when notifications are off. The delivered ones are listed so that those an earlier run left
//! can be withdrawn (through GPUI). It never sets a delegate on the notification center: that is
//! GPUI's, and two would lose clicks.
//!
//! Every call needs a real app bundle: `UNUserNotificationCenter` aborts the process without one
//! (a bare debug binary), so each returns at once when the process has no bundle identifier.

use async_channel::Sender;
use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_foundation::{NSArray, NSBundle, NSError};
use objc2_user_notifications::{UNAuthorizationOptions, UNAuthorizationStatus, UNNotification, UNNotificationSettings, UNUserNotificationCenter};
use std::ptr::NonNull;

/// The identifier of the running app bundle; `None` for a bare binary (`make dev`).
pub fn bundle_id() -> Option<String> {
    NSBundle::mainBundle().bundleIdentifier().map(|id| id.to_string())
}

/// What the user chose, as the system reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthStatus {
    NotDetermined,
    Denied,
    /// Allowed, or one of the quieter ways of allowing.
    Allowed,
}

/// What the app hears about the permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthEvent {
    /// `request` came back: the question is no longer on screen.
    Answered,
    /// What `query` read.
    Status(AuthStatus),
}

/// Shows the system's question once (macOS asks only the first time); later calls just return
/// the answer it has. `AuthEvent::Answered` comes on `tx` once the question is settled: until
/// then macOS may already report `Denied`.
pub fn request(tx: Sender<AuthEvent>) {
    if bundle_id().is_none() {
        return;
    }
    let completion = RcBlock::new(move |granted: Bool, error: *mut NSError| {
        // SAFETY: when non-null, `error` is a valid NSError for the call.
        if let Some(error) = unsafe { error.as_ref() } {
            eprintln!("notifications: authorization failed: {}", error.localizedDescription());
        } else {
            println!("notifications: authorization {}", if granted.as_bool() { "granted" } else { "denied" });
        }
        let _ = tx.try_send(AuthEvent::Answered);
    });
    UNUserNotificationCenter::currentNotificationCenter().requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound, &completion);
}

/// Asks what the user chose; the answer comes on `tx` from a system thread. Without a bundle
/// nothing is sent.
pub fn query(tx: Sender<AuthEvent>) {
    if bundle_id().is_none() {
        return;
    }
    let completion = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
        // SAFETY: the settings object is valid for the duration of the callback.
        let status = unsafe { settings.as_ref() }.authorizationStatus();
        let status = match status {
            UNAuthorizationStatus::NotDetermined => AuthStatus::NotDetermined,
            UNAuthorizationStatus::Denied => AuthStatus::Denied,
            _ => AuthStatus::Allowed,
        };
        let _ = tx.try_send(AuthEvent::Status(status));
    });
    UNUserNotificationCenter::currentNotificationCenter().getNotificationSettingsWithCompletionHandler(&completion);
}

/// The identifiers (our tags) of the app's notifications still in the notification center; they
/// come on `tx` from a system thread. Without a bundle nothing is sent.
pub fn delivered(tx: Sender<Vec<String>>) {
    if bundle_id().is_none() {
        return;
    }
    let completion = RcBlock::new(move |notifications: NonNull<NSArray<UNNotification>>| {
        // SAFETY: the array is valid for the duration of the callback.
        let notifications = unsafe { notifications.as_ref() };
        let identifiers = notifications.to_vec().iter().map(|n| n.request().identifier().to_string()).collect();
        let _ = tx.try_send(identifiers);
    });
    UNUserNotificationCenter::currentNotificationCenter().getDeliveredNotificationsWithCompletionHandler(&completion);
}
