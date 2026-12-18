//! How hot the device is and whether it is saving power (Phase 100A12).
//!
//! macOS and iOS say both through `NSProcessInfo`: its `thermalState` (nominal, fair, serious,
//! critical) and `isLowPowerModeEnabled`, which the player turns on in Settings or Control
//! Centre (and macOS on battery, where the user asked for it). Reading them costs one
//! Objective-C message each, so the engine asks once a second rather than waiting for
//! `NSProcessInfo`'s notifications. Android's thermal headroom (Phase 100B8) arrives through
//! the same [`PowerState`]; elsewhere [`read`] answers `None`, and nothing is stepped down.

/// How hot the device says it is, coolest first: Apple's four thermal states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Heat {
    Nominal,
    Fair,
    Serious,
    Critical,
}

impl Heat {
    /// `NSProcessInfoThermalState`: 0 nominal, 1 fair, 2 serious, 3 critical. A value from a
    /// later SDK is taken as the nearest one known.
    pub fn from_apple(state: isize) -> Self {
        match state {
            ..=0 => Self::Nominal,
            1 => Self::Fair,
            2 => Self::Serious,
            _ => Self::Critical,
        }
    }

    /// The state's name, for the log and `ACKEE_THERMAL_STATE`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Nominal => "nominal",
            Self::Fair => "fair",
            Self::Serious => "serious",
            Self::Critical => "critical",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [Self::Nominal, Self::Fair, Self::Serious, Self::Critical]
            .into_iter()
            .find(|heat| heat.name().eq_ignore_ascii_case(name.trim()))
    }
}

/// The device's heat and power saving, as the platform reports them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerState {
    pub heat: Heat,
    /// Low Power Mode, which the engine takes as the player's battery saver.
    pub low_power: bool,
}

/// The variable that stands in for the platform's heat, to try a game hot without heating
/// the device: `ACKEE_THERMAL_STATE=serious`. Low Power Mode is still the platform's.
pub const THERMAL_STATE_ENV: &str = "ACKEE_THERMAL_STATE";

/// The device's state now, or `None` where the platform does not say.
pub fn read() -> Option<PowerState> {
    let platform = platform_state();
    let forced = std::env::var(THERMAL_STATE_ENV)
        .ok()
        .and_then(|name| Heat::parse(&name));
    match (platform, forced) {
        (Some(state), Some(heat)) => Some(PowerState { heat, ..state }),
        (None, Some(heat)) => Some(PowerState {
            heat,
            low_power: false,
        }),
        (state, None) => state,
    }
}

/// The game's memory as the system counts it (Phase 100A22).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryState {
    /// The process's footprint in bytes: what iOS ends an app over, and Activity Monitor's
    /// Memory column on a Mac. On Apple silicon it counts the GPU's allocations too.
    pub footprint: u64,
    /// How much more iOS lets the app take before it ends it; `None` on a Mac, which swaps.
    pub available: Option<u64>,
    /// The machine's memory in bytes.
    pub physical: Option<u64>,
}

impl MemoryState {
    /// The memory budget a game is held to here (`docs/perf.md`, *Phones, tablets and the
    /// Mac*): half of what the system lets the app have. On iOS that is the footprint and what
    /// is still available (about 3 GB on a 6 GB iPhone, so 1.5 GB); on a Mac, half the
    /// machine's memory, since what the game takes the editor, Xcode and the build cannot.
    pub fn budget(&self) -> Option<u64> {
        match (self.available, self.physical) {
            (Some(available), _) => Some((self.footprint + available) / 2),
            (None, Some(physical)) => Some(physical / 2),
            (None, None) => None,
        }
    }
}

/// The game's memory now, where the platform says (macOS and iOS).
pub fn memory() -> Option<MemoryState> {
    #[cfg(all(target_vendor = "apple", not(target_arch = "wasm32")))]
    return apple::memory();
    #[cfg(not(all(target_vendor = "apple", not(target_arch = "wasm32"))))]
    None
}

/// What the operating system counts against the process, in bytes: what Task Manager shows
/// and what decides whether an allocation can be made at all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProcessMemory {
    /// The process's pages in physical memory now ("Memory" in Task Manager is the private
    /// part of it), and the most there have been.
    pub working_set: u64,
    pub peak_working_set: u64,
    /// The private memory the process has committed ("Commit size"), whether or not it is in
    /// physical memory: what the system's commit limit is spent on, and what a process that
    /// fails to allocate has run out of. The most it has been.
    pub commit: u64,
    pub peak_commit: u64,
}

/// The process's working set and commit charge, on Windows (ADR 0161); `None` elsewhere.
pub fn process_memory() -> Option<ProcessMemory> {
    #[cfg(windows)]
    return windows_process::read();
    #[cfg(not(windows))]
    None
}

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "GetProcessMemoryInfo is a foreign call (scripts/unsafe-allow.toml)"
)]
mod windows_process {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::GetCurrentProcess;

    pub(super) fn read() -> Option<super::ProcessMemory> {
        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        // SAFETY: the pseudo handle of this process, and a counters struct whose size is given
        // in `cb` and passed as `cb`, which the call fills and does not keep.
        unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) }.ok()?;
        Some(super::ProcessMemory {
            working_set: counters.WorkingSetSize as u64,
            peak_working_set: counters.PeakWorkingSetSize as u64,
            commit: counters.PagefileUsage as u64,
            peak_commit: counters.PeakPagefileUsage as u64,
        })
    }
}

/// The battery's charge, 0 to 1, where the platform says (iOS; `None` on a Mac and where the
/// device has no battery).
pub fn battery() -> Option<f32> {
    #[cfg(target_os = "ios")]
    return apple::battery();
    #[cfg(not(target_os = "ios"))]
    None
}

#[cfg(all(target_vendor = "apple", not(target_arch = "wasm32")))]
fn platform_state() -> Option<PowerState> {
    apple::read()
}

#[cfg(not(all(target_vendor = "apple", not(target_arch = "wasm32"))))]
fn platform_state() -> Option<PowerState> {
    None
}

#[cfg(all(target_vendor = "apple", not(target_arch = "wasm32")))]
#[expect(
    unsafe_code,
    reason = "NSProcessInfo is reached by Objective-C messages, which objc2 cannot check \
              without its Foundation crate on iOS (scripts/unsafe-allow.toml)"
)]
mod apple {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};

    use super::{Heat, PowerState};

    /// The fields of Mach's `task_vm_info` up to `phys_footprint` (its first revision):
    /// `task_info` fills as much of the struct as the count it is given asks for.
    #[repr(C)]
    #[derive(Default)]
    struct TaskVmInfo {
        virtual_size: u64,
        region_count: i32,
        page_size: i32,
        resident_size: u64,
        resident_size_peak: u64,
        device: u64,
        device_peak: u64,
        internal: u64,
        internal_peak: u64,
        external: u64,
        external_peak: u64,
        reusable: u64,
        reusable_peak: u64,
        purgeable_volatile_pmap: u64,
        purgeable_volatile_resident: u64,
        purgeable_volatile_virtual: u64,
        compressed: u64,
        compressed_peak: u64,
        compressed_lifetime: u64,
        phys_footprint: u64,
    }

    /// `TASK_VM_INFO` in `<mach/task_info.h>`.
    const TASK_VM_INFO: u32 = 22;

    #[cfg(target_os = "ios")]
    unsafe extern "C" {
        /// `<os/proc.h>`, iOS 13: the bytes the app may still take before iOS ends it.
        fn os_proc_available_memory() -> usize;
    }

    pub(super) fn memory() -> Option<super::MemoryState> {
        let mut info = TaskVmInfo::default();
        let mut count = (size_of::<TaskVmInfo>() / size_of::<libc::natural_t>())
            as libc::mach_msg_type_number_t;
        // SAFETY: `task_info` on this task with `TASK_VM_INFO` writes at most `count` natural_t
        // words into `info`, which is that size, and sets `count` to what it wrote.
        let result = unsafe {
            // libc points at the mach2 crate for `mach_task_self`; one call does not need it.
            #[expect(
                deprecated,
                reason = "one call to mach_task_self, without the mach2 crate"
            )]
            let task = libc::mach_task_self();
            libc::task_info(task, TASK_VM_INFO, (&raw mut info).cast(), &mut count)
        };
        if result != libc::KERN_SUCCESS {
            return None;
        }
        #[cfg(target_os = "ios")]
        // SAFETY: a call without arguments that only reads the process's memory limit.
        let available = Some(unsafe { os_proc_available_memory() } as u64).filter(|&a| a > 0);
        #[cfg(not(target_os = "ios"))]
        let available = None;
        let mut physical = 0u64;
        let mut size = size_of::<u64>();
        // SAFETY: `hw.memsize` is a 64-bit integer, written into `physical`, whose size is
        // given; no new value is set.
        let found = unsafe {
            libc::sysctlbyname(
                c"hw.memsize".as_ptr(),
                (&raw mut physical).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        } == 0;
        Some(super::MemoryState {
            footprint: info.phys_footprint,
            available,
            physical: found.then_some(physical),
        })
    }

    /// UIDevice's `batteryLevel`, with monitoring turned on the first time (it reads -1 until
    /// then, and where there is no battery).
    #[cfg(target_os = "ios")]
    pub(super) fn battery() -> Option<f32> {
        let class = AnyClass::get(c"UIDevice")?;
        // SAFETY: `currentDevice` is UIDevice's shared instance; `setBatteryMonitoringEnabled:`
        // takes a BOOL and `batteryLevel` returns a float, both on the main thread, where the
        // runner asks.
        unsafe {
            let device: Option<Retained<AnyObject>> = msg_send![class, currentDevice];
            let device = device?;
            let _: () = msg_send![&*device, setBatteryMonitoringEnabled: true];
            let level: f32 = msg_send![&*device, batteryLevel];
            (level >= 0.0).then_some(level)
        }
    }

    pub(super) fn read() -> Option<PowerState> {
        let class = AnyClass::get(c"NSProcessInfo")?;
        // SAFETY: `processInfo` is NSProcessInfo's class method returning the process's shared
        // instance; `thermalState` returns an NSInteger and `isLowPowerModeEnabled` a BOOL
        // (both on every macOS and iOS this engine supports), read while the instance is held.
        unsafe {
            let info: Option<Retained<AnyObject>> = msg_send![class, processInfo];
            let info = info?;
            let state: isize = msg_send![&*info, thermalState];
            let low_power: bool = msg_send![&*info, isLowPowerModeEnabled];
            Some(PowerState {
                heat: Heat::from_apple(state),
                low_power,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_memory_budget_is_half_what_the_system_lets_the_game_have() {
        const GB: u64 = 1 << 30;
        // An iPhone 14: about 3 GB before iOS ends the app.
        let phone = MemoryState {
            footprint: GB / 2,
            available: Some(GB * 5 / 2),
            physical: Some(6 * GB),
        };
        assert_eq!(phone.budget(), Some(GB * 3 / 2));
        // An 8 GB Mac: half of it.
        let mac = MemoryState {
            footprint: GB,
            available: None,
            physical: Some(8 * GB),
        };
        assert_eq!(mac.budget(), Some(4 * GB));
        if cfg!(all(target_vendor = "apple", not(miri))) {
            let now = memory().expect("macOS says");
            assert!(now.footprint > 0 && now.physical.is_some_and(|p| p > now.footprint));
        }
    }

    #[test]
    fn apple_s_thermal_states_in_order() {
        assert_eq!(Heat::from_apple(0), Heat::Nominal);
        assert_eq!(Heat::from_apple(1), Heat::Fair);
        assert_eq!(Heat::from_apple(2), Heat::Serious);
        assert_eq!(Heat::from_apple(3), Heat::Critical);
        assert_eq!(Heat::from_apple(7), Heat::Critical);
        assert_eq!(Heat::from_apple(-1), Heat::Nominal);
        assert!(Heat::Fair > Heat::Nominal && Heat::Critical > Heat::Serious);
    }

    #[test]
    fn a_state_by_name() {
        assert_eq!(Heat::parse("Serious"), Some(Heat::Serious));
        assert_eq!(Heat::parse(" critical "), Some(Heat::Critical));
        assert_eq!(Heat::parse("toasty"), None);
        for heat in [Heat::Nominal, Heat::Fair, Heat::Serious, Heat::Critical] {
            assert_eq!(Heat::parse(heat.name()), Some(heat));
        }
    }

    /// A Mac or an iOS device answers; the state is whatever it is as the test runs.
    #[cfg(all(target_vendor = "apple", not(target_arch = "wasm32")))]
    #[test]
    fn this_mac_says_how_hot_it_is() {
        assert!(apple::read().is_some());
    }
}
