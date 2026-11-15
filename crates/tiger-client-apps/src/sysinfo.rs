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
