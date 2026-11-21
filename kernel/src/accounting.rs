//! Memory and latency counters that several subsystems publish and
//! `/sys/memory`, `/sys/latency` report. Plain atomics: publishing a number must
//! never take a lock or allocate.

use core::sync::atomic::{AtomicU64, Ordering};

/// Bytes of window-manager backing store (decorated frame pixels per window).
pub static WM_BACKING_BYTES: AtomicU64 = AtomicU64::new(0);
/// Bytes of retained glass bodies across all windows.
pub static WM_GLASS_CACHE_BYTES: AtomicU64 = AtomicU64::new(0);
/// Bytes of the desktop's fixed buffers: display back buffer and wallpaper.
pub static DESKTOP_FIXED_BYTES: AtomicU64 = AtomicU64::new(0);
/// Bytes of the initramfs boot module that were returned to the frame allocator.
pub static RECLAIMED_MODULE_BYTES: AtomicU64 = AtomicU64::new(0);
/// Size of the initramfs boot module as loaded.
pub static INITRAMFS_BYTES: AtomicU64 = AtomicU64::new(0);

pub fn get(counter: &AtomicU64) -> u64 {
    counter.load(Ordering::Relaxed)
}
