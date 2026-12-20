//! Windows' timer, kept fine for as long as the window runs.
//!
//! Windows wakes a waiting program on a tick of 15.6 ms unless it asks for a finer one, and from
//! Windows 11 on it stops honouring that for a program whose windows are covered. A frame that waits
//! on such a tick, in the driver's latency sleep as much as in ours, lasts 15.6 ms however little
//! work is in it: a game behind another window, or one Windows takes for covered, ran at 64 fps.

#![expect(
    unsafe_code,
    reason = "timeBeginPeriod and SetProcessInformation are Windows API calls"
)]

use windows::Win32::Media::timeBeginPeriod;
use windows::Win32::System::Threading::{
    GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
    ProcessPowerThrottling, SetProcessInformation,
};

/// Asks for a 1 ms timer, and for it to hold while the window is covered. Both end with the process.
/// Answers whether each was granted; before Windows 11 the second is refused, and not needed.
pub fn keep_fine() -> (bool, bool) {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        StateMask: 0,
    };
    // SAFETY: `state` outlives the call, which reads the size given; the handle is this process's own
    // and needs no closing; timeBeginPeriod takes a number.
    unsafe {
        let fine = timeBeginPeriod(1) == 0;
        let held = SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            std::ptr::from_ref(&state).cast(),
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
        .is_ok();
        (fine, held)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_fine_timer_is_granted() {
        assert!(super::keep_fine().0);
    }
}
