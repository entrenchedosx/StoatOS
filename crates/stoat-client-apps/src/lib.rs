//! Stoat Desktop applications compiled into isolated userspace executables.
//!
//! The editor, browser and shell sources are shared with the compatibility
//! kernel applications. Only this service layer can invoke kernel interfaces.
#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod apps;
pub mod browser_audio;
pub mod browser_net;
pub mod clipboard;
pub mod desktop;
pub mod drag;
pub mod fs;
pub mod process;
pub mod runner;
pub mod sysinfo;
pub mod time;
pub mod tls;
pub use stoat_ui::ui;
pub use stoat_ui::{controls, dialog, picker};

pub mod log {
    pub use crate::client_info as error;
    pub use crate::client_info as info;
}

#[macro_export]
macro_rules! client_info {
    ($tag:expr, $($args:tt)*) => {{
        $crate::log_message($tag, core::format_args!($($args)*));
    }};
}

#[doc(hidden)]
pub fn log_message(tag: &str, args: core::fmt::Arguments<'_>) {
    // Host unit tests run these applications outside the guest, where the
    // system call instruction behind `print` does not exist.
    #[cfg(not(test))]
    {
        use alloc::format;
        stoat_rt::print(&format!("{tag}: {args}\n"));
    }
    #[cfg(test)]
    let _ = (tag, args);
}
