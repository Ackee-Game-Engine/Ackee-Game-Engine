//! ABI 1.21 engine functions: consent to crash reports and telemetry.
//!
//! The player's answers live in their settings (`privacy.crash_reports`, `privacy.telemetry`:
//! 1 agreed, 0 refused, absent not asked), which the engine reads when they load and whenever
//! gameplay changes them (`ackee_engine::game::apply_privacy`), so these calls are a typed way
//! to the same two settings: what `setting_get` and `setting_set` would read and write by name.
//! Recording an answer changes what the game sends, so it is refused in a parallel tick; the
//! reads are not.

use std::ffi::c_void;

use ackee_scene::PlayerSettings;
use ackee_script_api::*;

use crate::api::{with_host, with_host_parallel_safe};

/// The setting a consent kind is kept under, or `None` for a kind that is not one.
fn setting(kind: u32) -> Option<&'static str> {
    match kind {
        ACKEE_CONSENT_CRASH_REPORTS => Some(ackee_report::CRASH_CONSENT_SETTING),
        ACKEE_CONSENT_TELEMETRY => Some(ackee_report::TELEMETRY_CONSENT_SETTING),
        _ => None,
    }
}

pub(crate) unsafe extern "C" fn consent_get(host: *mut c_void, kind: u32) -> i32 {
    let Some(name) = setting(kind) else {
        return ACKEE_CONSENT_UNSET;
    };
    with_host_parallel_safe(host, ACKEE_CONSENT_UNSET, |_, world| {
        let value = world
            .resource::<PlayerSettings>()
            .and_then(|settings| settings.values.get(name).copied());
        match ackee_report::Consent::from_setting(value) {
            ackee_report::Consent::Unset => ACKEE_CONSENT_UNSET,
            ackee_report::Consent::Granted => ACKEE_CONSENT_GRANTED,
            ackee_report::Consent::Refused => ACKEE_CONSENT_REFUSED,
        }
    })
}

pub(crate) unsafe extern "C" fn consent_set(host: *mut c_void, kind: u32, granted: bool) -> bool {
    let Some(name) = setting(kind) else {
        return false;
    };
    with_host(host, false, |_, world| {
        let Some(settings) = world.resource_mut::<PlayerSettings>() else {
            return false;
        };
        let value = if granted { 1.0 } else { 0.0 };
        if settings.values.get(name) != Some(&value) {
            settings.values.insert(name.to_owned(), value);
            settings.dirty = true;
        }
        true
    })
}

pub(crate) unsafe extern "C" fn crash_reports_pending(host: *mut c_void) -> u32 {
    with_host_parallel_safe(host, 0, |_, _| ackee_report::pending_reports())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kinds_name_the_settings() {
        assert_eq!(
            setting(ACKEE_CONSENT_CRASH_REPORTS),
            Some("privacy.crash_reports")
        );
        assert_eq!(setting(ACKEE_CONSENT_TELEMETRY), Some("privacy.telemetry"));
        assert_eq!(setting(7), None);
    }
}
