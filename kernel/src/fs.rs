//! The kernel's virtual file system.
//!
//! * `/` is a RAM filesystem populated at boot from the Limine `initramfs.tar`
//!   module. **It is volatile**: nothing is ever written to disk.
//! * `/sys` is a read-only filesystem whose files are generated from live kernel state.

use alloc::boxed::Box;

use tiger_vfs::genfs::GeneratedFs;
use tiger_vfs::ramfs::RamFs;
use tiger_vfs::{Vfs, tar};

use crate::sync::{Once, SpinLock};
use crate::sysinfo;

static VFS: Once<SpinLock<Vfs>> = Once::new();

/// Directories every system has, whether or not the initramfs provides them.
const STANDARD_DIRS: [&str; 5] = ["/tmp", "/etc", "/home", "/home/tiger", "/usr"];

/// Builds the root filesystem and mounts `/sys`. Requires the heap.
/// Returns the number of files unpacked from the initramfs.
pub fn init(initramfs: Option<&[u8]>) -> usize {
    let mut root = RamFs::new();
    let mut files = 0;
    match initramfs {
        Some(archive) => match tar::unpack(archive, &mut root) {
            Ok(stats) => {
                files = stats.files;
                crate::log::info!(
                    "vfs",
                    "initramfs unpacked: {} files, {} directories, {} bytes",
                    stats.files,
                    stats.directories,
                    stats.bytes
                );
            }
            Err(e) => crate::log::error!("vfs", "initramfs is corrupt ({e}); starting with an empty root"),
        },
        None => crate::log::warn!("vfs", "no initramfs module; starting with an empty root"),
    }

    let mut vfs = Vfs::new();
    vfs.mount("/", Box::new(root)).expect("mounting the root filesystem");
    for dir in STANDARD_DIRS {
        vfs.create_dir_all(dir).expect("creating standard directories");
    }

    let sysfs = GeneratedFs::new("sysfs")
        .with_file("version", || sysinfo::version_line() + "\n")
        .with_file("os-release", sysinfo::os_release)
        .with_file("uptime", sysinfo::uptime_text)
        .with_file("meminfo", sysinfo::meminfo_text)
        .with_file("cpuinfo", sysinfo::cpuinfo_text)
        .with_file("display", sysinfo::display_text)
        .with_file("boot", sysinfo::boot_text)
        .with_file("memmap", sysinfo::memmap_text)
        .with_file("interrupts", sysinfo::interrupts_text)
        .with_file("render", sysinfo::render_text)
        .with_file("kmsg", sysinfo::kernel_log_text);
    vfs.mount("/sys", Box::new(sysfs)).expect("mounting /sys");
    for (point, name) in vfs.mounts() {
        crate::log::info!("vfs", "mounted {name} at {point}");
    }

    assert!(VFS.set(SpinLock::new("vfs", vfs)).is_ok(), "filesystem initialised twice");
    files
}

/// Runs `f` with exclusive access to the filesystem.
///
/// The lock disables interrupts, so keep `f` short and never call back into
/// code that needs the filesystem.
pub fn with<R>(f: impl FnOnce(&mut Vfs) -> R) -> R {
    f(&mut VFS.expect("virtual filesystem").lock())
}
