//! The system's permission prompts on iOS (Phase 100A19): the microphone and the camera
//! through AVFoundation, notifications through UserNotifications.
//!
//! The reasons are the ones the app's Info.plist carries, which `ackee package --target ios`
//! wrote from `[permissions]`: iOS ends an app that asks without one. The player's answer
//! comes on a queue of the system's and waits for [`answers`], which the runner hands to
//! [`Permissions`](crate::permissions::Permissions) at the next frame.

use crate::permissions::{Permission, PermissionState};

/// Apple's `AVAuthorizationStatus`.
pub fn capture_status(value: isize) -> PermissionState {
    match value {
        0 => PermissionState::NotAsked,
        1 => PermissionState::Restricted,
        3 => PermissionState::Granted,
        _ => PermissionState::Denied,
    }
}

/// Apple's `UNAuthorizationStatus`: authorized, provisional and ephemeral may all notify.
pub fn notification_status(value: isize) -> PermissionState {
    match value {
        0 => PermissionState::NotAsked,
        2..=4 => PermissionState::Granted,
        _ => PermissionState::Denied,
    }
}

/// `AVMediaType`'s value for a permission that is AVFoundation's.
pub fn media_type(permission: Permission) -> Option<&'static str> {
    match permission {
        Permission::Microphone => Some("soun"),
        Permission::Camera => Some("vide"),
        Permission::Notifications => None,
    }
}

#[cfg(target_os = "ios")]
pub use platform::{IosPermissions, answers};

#[cfg(target_os = "ios")]
#[expect(
    unsafe_code,
    reason = "AVFoundation, UserNotifications and the bundle are reached by Objective-C \
              messages, which objc2 cannot check (scripts/unsafe-allow.toml)"
)]
mod platform {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use block2::RcBlock;
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2_foundation::NSString;

    use super::{capture_status, media_type, notification_status};
    use crate::permissions::{Permission, PermissionBackend, PermissionState, Permissions};

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "UserNotifications", kind = "framework")]
    unsafe extern "C" {}

    static ANSWERS: Mutex<Vec<(Permission, PermissionState)>> = Mutex::new(Vec::new());

    fn push(permission: Permission, state: PermissionState) {
        ANSWERS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((permission, state));
    }

    /// The player's answers since the last call.
    pub fn answers() -> Vec<(Permission, PermissionState)> {
        std::mem::take(
            &mut *ANSWERS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// The device's permissions.
    #[derive(Debug)]
    pub struct IosPermissions;

    impl IosPermissions {
        /// The permissions resource for a game on this device, with Info.plist's reasons.
        pub fn resource() -> Permissions {
            let reasons: BTreeMap<_, _> = Permission::ALL
                .into_iter()
                .filter_map(|permission| {
                    Some((permission, plist_text(permission.info_plist_key()?)?))
                })
                .collect();
            read_notifications();
            Permissions::new(Box::new(Self), reasons)
        }
    }

    impl PermissionBackend for IosPermissions {
        fn state(&self, permission: Permission) -> PermissionState {
            // Notifications answer later, through `read_notifications`.
            let Some(media) = media_type(permission) else {
                return PermissionState::NotAsked;
            };
            let Some(class) = AnyClass::get(c"AVCaptureDevice") else {
                return PermissionState::Unavailable;
            };
            let media = NSString::from_str(media);
            // SAFETY: AVCaptureDevice's class method takes an AVMediaType, a string, and
            // returns an AVAuthorizationStatus.
            capture_status(unsafe { msg_send![class, authorizationStatusForMediaType: &*media] })
        }

        fn prompt(&mut self, permission: Permission) {
            ackee_core::log::info!(permission = permission.name(), "asking the player");
            let answer = move |granted: bool| {
                push(
                    permission,
                    if granted {
                        PermissionState::Granted
                    } else {
                        PermissionState::Denied
                    },
                );
            };
            let Some(media) = media_type(permission) else {
                let Some(centre) = notification_centre() else {
                    return push(permission, PermissionState::Unavailable);
                };
                let done = RcBlock::new(move |granted: Bool, _error: *mut AnyObject| {
                    answer(granted.as_bool());
                });
                // Badge, sound and alert.
                let options: usize = 1 | 2 | 4;
                // SAFETY: UNUserNotificationCenter's request takes a UNAuthorizationOptions and
                // a block of a BOOL and an NSError, which it copies.
                unsafe {
                    let _: () = msg_send![
                        &centre,
                        requestAuthorizationWithOptions: options,
                        completionHandler: &*done
                    ];
                }
                return;
            };
            let Some(class) = AnyClass::get(c"AVCaptureDevice") else {
                return push(permission, PermissionState::Unavailable);
            };
            let media = NSString::from_str(media);
            let done = RcBlock::new(move |granted: Bool| answer(granted.as_bool()));
            // SAFETY: AVCaptureDevice's request takes an AVMediaType and a block of a BOOL,
            // which it copies. `Permissions` asks only where Info.plist has the reason.
            unsafe {
                let _: () = msg_send![
                    class,
                    requestAccessForMediaType: &*media,
                    completionHandler: &*done
                ];
            }
        }
    }

    fn notification_centre() -> Option<Retained<AnyObject>> {
        let class = AnyClass::get(c"UNUserNotificationCenter")?;
        // SAFETY: the app's shared notification centre.
        unsafe { msg_send![class, currentNotificationCenter] }
    }

    /// Asks where notifications stand from an earlier run, without asking the player.
    fn read_notifications() {
        let Some(centre) = notification_centre() else {
            return;
        };
        let done = RcBlock::new(|settings: *mut AnyObject| {
            // SAFETY: the block is handed a UNNotificationSettings alive for the call, whose
            // `authorizationStatus` is a UNAuthorizationStatus.
            let state = unsafe {
                settings
                    .as_ref()
                    .map(|settings| notification_status(msg_send![settings, authorizationStatus]))
            };
            if let Some(state) = state.filter(|state| *state != PermissionState::NotAsked) {
                push(Permission::Notifications, state);
            }
        });
        // SAFETY: takes a block of a UNNotificationSettings, which it copies.
        unsafe {
            let _: () = msg_send![&centre, getNotificationSettingsWithCompletionHandler: &*done];
        }
    }

    /// A text value of the app's Info.plist.
    fn plist_text(key: &str) -> Option<String> {
        let class = AnyClass::get(c"NSBundle")?;
        let key = NSString::from_str(key);
        // SAFETY: NSBundle's main bundle and its Info.plist value for a key; the keys asked
        // for hold strings.
        let value: Option<Retained<NSString>> = unsafe {
            let bundle: Retained<AnyObject> = msg_send![class, mainBundle];
            msg_send![&bundle, objectForInfoDictionaryKey: &*key]
        };
        value.map(|text| text.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apples_numbers_say_where_a_permission_stands() {
        assert_eq!(capture_status(0), PermissionState::NotAsked);
        assert_eq!(capture_status(1), PermissionState::Restricted);
        assert_eq!(capture_status(2), PermissionState::Denied);
        assert_eq!(capture_status(3), PermissionState::Granted);
        assert_eq!(notification_status(1), PermissionState::Denied);
        assert_eq!(notification_status(3), PermissionState::Granted);
        assert_eq!(media_type(Permission::Notifications), None);
    }
}
