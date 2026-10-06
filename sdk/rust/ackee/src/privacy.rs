//! What the player agreed to share (ABI 1.21): crash reports and telemetry, each asked for
//! separately.
//!
//! A game that names a crash service (`[crash] dsn`) or a telemetry endpoint
//! (`[telemetry] endpoint`) asks the player, in its own first-launch screen or options, and
//! records the answer with [`Context::set_consent`]; nothing is sent until the answer is yes.
//! The answers are kept in the player's settings, so they last between runs.
//! [`Context::crash_reports_pending`] says whether the game closed unexpectedly before, for a
//! prompt that mentions it.
//!
//! On an engine older than 1.21 there is nothing to ask: [`Context::consent`] answers
//! [`Consent::Unset`] and [`Context::set_consent`] `false`.

use ackee_script_api::*;

use crate::Context;

/// What the player is asked to share.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sharing {
    /// Crash reports, sent to the game's crash service on the next start.
    CrashReports = ACKEE_CONSENT_CRASH_REPORTS,
    /// Anonymous telemetry: the machine, load times, frame times.
    Telemetry = ACKEE_CONSENT_TELEMETRY,
}

/// The player's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Consent {
    /// Not asked yet: nothing is sent.
    #[default]
    Unset,
    Granted,
    Refused,
}

impl Context<'_> {
    /// Whether the engine has the consent calls (ABI 1.21).
    pub fn has_consent(&self) -> bool {
        self.api().abi_minor >= ACKEE_CONSENT_MINOR
    }

    /// What the player agreed to share of `kind`.
    pub fn consent(&self, kind: Sharing) -> Consent {
        if !self.has_consent() {
            return Consent::Unset;
        }
        // SAFETY: no pointers.
        match unsafe { (self.api().consent_get)(self.raw.host, kind as u32) } {
            ACKEE_CONSENT_GRANTED => Consent::Granted,
            ACKEE_CONSENT_REFUSED => Consent::Refused,
            _ => Consent::Unset,
        }
    }

    /// Records the player's answer: kept in their settings and acted on from the end of the
    /// frame. False on an older engine, in a run without player settings, or in a parallel
    /// tick.
    pub fn set_consent(&mut self, kind: Sharing, granted: bool) -> bool {
        if !self.has_consent() {
            return false;
        }
        // SAFETY: no pointers.
        unsafe { (self.api().consent_set)(self.raw.host, kind as u32, granted) }
    }

    /// How many crash reports earlier runs left unsent.
    pub fn crash_reports_pending(&self) -> u32 {
        if !self.has_consent() {
            return 0;
        }
        // SAFETY: no pointers.
        unsafe { (self.api().crash_reports_pending)(self.raw.host) }
    }
}
