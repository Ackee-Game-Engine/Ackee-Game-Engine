//! The machine a report was written on.

use serde::{Deserialize, Serialize};

/// The operating system, the CPU and the memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemInfo {
    /// `windows`, `linux`, ...
    pub os: String,
    /// The version the OS reports (`10.0.26200` on Windows 11, `15.3.1` on macOS), or
    /// `unknown`.
    pub os_version: String,
    /// `x86_64`, `aarch64`, ...
    pub arch: String,
    /// The CPU's brand string, or `unknown`.
    pub cpu: String,
    pub logical_cores: u32,
    /// Physical memory in MiB, or 0 if unknown.
    pub memory_mib: u64,
}

impl SystemInfo {
    /// This machine.
    pub fn current() -> Self {
        Self {
            os: std::env::consts::OS.to_owned(),
            os_version: os_version().unwrap_or_else(|| "unknown".to_owned()),
            arch: std::env::consts::ARCH.to_owned(),
            cpu: cpu_brand().unwrap_or_else(|| "unknown".to_owned()),
            logical_cores: std::thread::available_parallelism()
                .map_or(0, |n| u32::try_from(n.get()).unwrap_or(u32::MAX)),
            memory_mib: memory_bytes().map_or(0, |bytes| bytes >> 20),
        }
    }
}

/// The brand string CPUID's extended leaves spell out, on x86-64.
#[cfg(target_arch = "x86_64")]
fn cpu_brand() -> Option<String> {
    use std::arch::x86_64::__cpuid;
    if __cpuid(0x8000_0000).eax < 0x8000_0004 {
        return None;
    }
    let mut bytes = Vec::with_capacity(48);
    for leaf in 0x8000_0002..=0x8000_0004 {
        let r = __cpuid(leaf);
        for word in [r.eax, r.ebx, r.ecx, r.edx] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
    }
    let brand = String::from_utf8_lossy(&bytes);
    let brand = brand.trim_matches(char::from(0)).trim();
    (!brand.is_empty()).then(|| brand.to_owned())
}

#[cfg(all(not(target_arch = "x86_64"), target_os = "linux"))]
fn cpu_brand() -> Option<String> {
    let info = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    info.lines()
        .find_map(|line| line.strip_prefix("model name"))
        .and_then(|rest| rest.split_once(':'))
        .map(|(_, name)| name.trim().to_owned())
}

#[cfg(all(not(target_arch = "x86_64"), target_os = "macos"))]
fn cpu_brand() -> Option<String> {
    sysctl("machdep.cpu.brand_string")
}

#[cfg(all(
    not(target_arch = "x86_64"),
    not(any(target_os = "linux", target_os = "macos"))
))]
fn cpu_brand() -> Option<String> {
    None
}

/// A value macOS's `sysctl` names (`kern.osproductversion`), read with the command rather
/// than `sysctlbyname`: a report is composed by a process that has not crashed, where starting
/// a program is cheap and safe, and the command needs no `unsafe`.
#[cfg(target_os = "macos")]
fn sysctl(name: &str) -> Option<String> {
    let output = std::process::Command::new("/usr/sbin/sysctl")
        .args(["-n", name])
        .output()
        .ok()?;
    let value = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (output.status.success() && !value.is_empty()).then_some(value)
}

#[cfg(windows)]
#[expect(unsafe_code, reason = "RtlGetVersion is a Windows API call")]
fn os_version() -> Option<String> {
    use windows::Wdk::System::SystemServices::RtlGetVersion;
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;

    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: u32::try_from(std::mem::size_of::<OSVERSIONINFOW>()).ok()?,
        ..Default::default()
    };
    // SAFETY: `info` is a valid, writable OSVERSIONINFOW whose size field is set, which is
    // all RtlGetVersion reads; it writes only within the struct. Unlike GetVersionEx, it
    // reports the real version whatever the executable's manifest says.
    let status = unsafe { RtlGetVersion(&mut info) };
    status.is_ok().then(|| {
        format!(
            "{}.{}.{}",
            info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber
        )
    })
}

#[cfg(target_os = "linux")]
fn os_version() -> Option<String> {
    let release = std::fs::read_to_string("/etc/os-release").ok()?;
    release
        .lines()
        .find_map(|line| line.strip_prefix("PRETTY_NAME="))
        .map(|name| name.trim_matches('"').to_owned())
}

/// The product version (`15.3.1`), as About This Mac gives it.
#[cfg(target_os = "macos")]
fn os_version() -> Option<String> {
    sysctl("kern.osproductversion")
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn os_version() -> Option<String> {
    None
}

#[cfg(windows)]
#[expect(unsafe_code, reason = "GlobalMemoryStatusEx is a Windows API call")]
fn memory_bytes() -> Option<u64> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    let mut status = MEMORYSTATUSEX {
        dwLength: u32::try_from(std::mem::size_of::<MEMORYSTATUSEX>()).ok()?,
        ..Default::default()
    };
    // SAFETY: `status` is a valid, writable MEMORYSTATUSEX with its length set, as
    // GlobalMemoryStatusEx requires; it writes only within the struct.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some(status.ullTotalPhys)
}

#[cfg(target_os = "linux")]
fn memory_bytes() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kib: u64 = info
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?
        .trim()
        .trim_end_matches("kB")
        .trim()
        .parse()
        .ok()?;
    Some(kib * 1024)
}

#[cfg(target_os = "macos")]
fn memory_bytes() -> Option<u64> {
    sysctl("hw.memsize")?.parse().ok()
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn memory_bytes() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_machine_is_described() {
        let info = SystemInfo::current();
        assert_eq!(info.os, std::env::consts::OS);
        assert!(info.logical_cores > 0);
        if cfg!(any(windows, target_os = "linux", target_os = "macos")) {
            assert_ne!(info.os_version, "unknown");
            assert!(info.memory_mib > 0);
        }
        if cfg!(any(target_arch = "x86_64", target_os = "macos")) {
            assert_ne!(info.cpu, "unknown");
        }
    }
}
