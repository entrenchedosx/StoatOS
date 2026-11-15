//! Live read-only kernel information through ordinary filesystem syscalls.
use alloc::{format, string::String};
pub struct Build;
impl Build {
    pub const VERSION: &'static str = env!("CARGO_PKG_VERSION");
    pub fn revision() -> String {
        read("/sys/version")
    }
}
pub(crate) fn read(path: &str) -> String {
    match crate::fs::with(|v| v.read_file(path)) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) => format!("{path}: {error}\n"),
    }
}
pub fn os_release() -> String {
    read("/sys/os-release")
}
pub fn applications() -> &'static str {
    "Ring 3 processes; compositor and drivers in kernel"
}
pub fn applications_badge() -> &'static str {
    "ISOLATED USERSPACE"
}
pub fn uptime_text() -> String {
    read("/sys/uptime")
}
pub fn version_line() -> String {
    read("/sys/version").trim_end().into()
}
pub fn meminfo_text() -> String {
    read("/sys/meminfo")
}
pub fn cpuinfo_text() -> String {
    read("/sys/cpuinfo")
}

/// The kernel reports the physical topology in `/sys/cpuinfo`; derive the
/// short online/detected count without a new privileged probe.
pub fn cpu_summary() -> String {
    let text = cpuinfo_text();
    let value = |label: &str| text.lines().find_map(|line| line.strip_prefix(label)).map(str::trim).unwrap_or("?");
    format!("{}/{} CPUs online", value("Processors online:"), value("Processors detected:"))
}
/// Per-CPU scheduling-event counters from the live `/sys/cpu` snapshot. These
/// are ticks the kernel actually handled, not a computed utilisation figure.
pub fn cpu_tick_summary() -> String {
    let text = read("/sys/cpu");
    let mut out = String::new();
    for line in text.lines().filter(|line| line.starts_with("cpu=")) {
        let field = |key: &str| line.split_whitespace().find_map(|part| part.strip_prefix(key))?.parse::<u64>().ok();
        let (Some(index), Some(ticks)) = (field("cpu="), field("ticks=")) else {
            continue;
        };
        if !out.is_empty() {
            out.push_str(" · ");
        }
        out.push_str(&format!("cpu{index} {ticks}"));
    }
    if out.is_empty() { String::from("not available") } else { out }
}
pub fn pci_text() -> String {
    read("/sys/pci")
}
pub fn net_text() -> String {
    read("/sys/net")
}
pub fn display_text() -> String {
    read("/sys/display")
}
pub fn boot_text() -> String {
    read("/sys/boot")
}
pub fn interrupts_text() -> String {
    read("/sys/interrupts")
}
pub fn kernel_log_text() -> String {
    read("/sys/kmsg")
}

/// Summarise the kernel's block-device inventory from `/sys/block`.
pub fn block_summary() -> String {
    let text = read("/sys/block");
    let mut devices = 0u64;
    let mut read_only = 0u64;
    let mut bytes = 0u64;
    for line in text.lines() {
        if !line.starts_with("name=") {
            continue;
        }
        devices += 1;
        let field = |key: &str| line.split_whitespace().find_map(|part| part.strip_prefix(key)?.parse::<u64>().ok()).unwrap_or(0);
        if field("read_only=") == 1 {
            read_only += 1;
        }
        bytes = bytes.saturating_add(field("sectors=").saturating_mul(field("logical_sector=")));
    }
    if devices == 0 {
        return String::from("no block devices registered");
    }
    format!("{devices} block device(s), {read_only} read-only, {bytes} bytes total")
}

/// Summarise the kernel's USB HID inventory from `/sys/usb`.
pub fn usb_summary() -> String {
    let text = read("/sys/usb");
    if text.contains("not present") || text.contains("not_implemented") {
        return String::from("no xHCI controller");
    }
    let keyboard = text.lines().any(|line| line == "usb_keyboard=ready");
    let mouse = text.lines().any(|line| line == "usb_mouse=ready");
    let devices = text.lines().find_map(|line| line.strip_prefix("devices=")).and_then(|value| value.parse::<u64>().ok()).unwrap_or(0);
    format!(
        "xHCI ready, {devices} HID device(s): keyboard {}, mouse {}",
        if keyboard { "ready" } else { "absent" },
        if mouse { "ready" } else { "absent" }
    )
}
