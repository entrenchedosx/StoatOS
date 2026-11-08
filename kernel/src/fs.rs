//! The kernel's virtual file system.
//!
//! * `/` is a RAM filesystem populated at boot from the Limine `initramfs.tar`
//!   module. `/home` is shadowed by a persistent data-disk mount when available.
//! * `/sys` is a read-only filesystem whose files are generated from live kernel state.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;

use tiger_vfs::cowfs;
use tiger_vfs::genfs::GeneratedFs;
use tiger_vfs::ramfs::RamFs;
use tiger_vfs::{FileSystem, NodeKind, Vfs, tar};

use crate::sync::{KMutex, Once};
use crate::sysinfo;

/// A sleeping mutex, not a spin lock: a file operation can wait on the disk, and
/// other threads must keep running (and queue behind it) while it does.
static VFS: Once<KMutex<Vfs>> = Once::new();
static MOUNT_TEXT: Once<String> = Once::new();
static STORAGE_TEXT: Once<String> = Once::new();

/// Directories every system has, whether or not the initramfs provides them.
const STANDARD_DIRS: [&str; 6] = ["/tmp", "/etc", "/home", "/home/tiger", "/home/tiger/Desktop", "/usr"];

/// Builds the root filesystem and mounts `/sys`. Requires the heap.
/// Returns the number of files unpacked from the initramfs.
pub fn init(initramfs: Option<&[u8]>) -> usize {
    let mut root = RamFs::new();
    let mut files = 0;
    if let Some(archive) = initramfs {
        crate::accounting::INITRAMFS_BYTES.store(archive.len() as u64, core::sync::atomic::Ordering::Relaxed);
    }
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

    if let Some(device) = crate::drivers::virtio_blk::discover_data() {
        let mut seed = RamFs::new();
        match copy_seed(&vfs, "/home", "/", &mut seed).and_then(|()| cowfs::mount(device, seed)) {
            Ok(diskfs) => {
                let kind = String::from(diskfs.name());
                let capacity = diskfs.space().expect("mounted disk capacity").total_bytes;
                vfs.mount("/home", diskfs).expect("mounting persistent /home");
                crate::log::info!("storage", "persistent /home mounted ({kind}, {capacity} bytes); synchronous flush on mutation");
            }
            Err(e) => crate::log::error!("storage", "persistent /home mount failed: {e}; home is VOLATILE this boot"),
        }
    } else {
        crate::log::warn!("storage", "TIGERDATA disk unavailable; home is VOLATILE this boot");
    }

    // These mount snapshots avoid recursively acquiring VFS from a generated
    // file callback. The mount table is fixed after boot.
    let mut mounts = String::new();
    for (point, kind) in vfs.mounts() {
        mounts.push_str(&format!("{kind} on {point}\n"));
    }
    mounts.push_str("sysfs on /sys\n");
    let initial_space = vfs.space("/home").expect("home mount capacity");
    let storage = format!(
        "total_bytes={}\nused_bytes_at_mount={}\npersistent={}\n",
        initial_space.total_bytes, initial_space.used_bytes, initial_space.persistent
    );
    assert!(MOUNT_TEXT.set(mounts).is_ok());
    assert!(STORAGE_TEXT.set(storage).is_ok());
    let sysfs = GeneratedFs::new("sysfs")
        .with_file("mounts", || MOUNT_TEXT.expect("mount text").clone())
        .with_file("storage", || {
            let mut text = STORAGE_TEXT.expect("storage text").clone();
            text.push_str(&crate::drivers::virtio_blk::io_stats_text());
            text
        })
        .with_file("clock", || {
            crate::time::wall_clock().map(|t| format!("{}\n", t.unix_timestamp())).unwrap_or_else(|| String::from("unavailable\n"))
        })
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
        .with_file("gui", crate::gui::status_text)
        .with_file("memory", sysinfo::memory_report_text)
        .with_file("latency", crate::latency::report)
        .with_file("files", crate::process::files_text)
        // Reading this file returns the report and starts a new measurement
        // interval, so a test can time one operation.
        .with_file("latency-reset", || {
            let report = crate::latency::report();
            crate::latency::reset();
            report
        })
        .with_file("kmsg", sysinfo::kernel_log_text);
    vfs.mount("/sys", Box::new(sysfs)).expect("mounting /sys");
    for (point, name) in vfs.mounts() {
        crate::log::info!("vfs", "mounted {name} at {point}");
    }

    assert!(VFS.set(KMutex::new("vfs", vfs)).is_ok(), "filesystem initialised twice");
    files
}

/// Runs `f` with exclusive access to the filesystem.
///
/// The lock is held while `f` runs, including across disk waits, with
/// interrupts enabled. Never call back into code that needs the filesystem, and
/// call this only where sleeping is allowed (or the lock is known to be free).
pub fn with<R>(f: impl FnOnce(&mut Vfs) -> R) -> R {
    f(&mut VFS.expect("virtual filesystem").lock())
}

fn copy_seed(vfs: &Vfs, source: &str, target: &str, seed: &mut RamFs) -> tiger_vfs::Result<()> {
    for entry in vfs.read_dir(source)? {
        let from = format!("{source}/{}", entry.name);
        let to = if target == "/" { format!("/{}", entry.name) } else { format!("{target}/{}", entry.name) };
        match entry.kind {
            NodeKind::Directory => {
                seed.create_dir(&to)?;
                copy_seed(vfs, &from, &to, seed)?;
            }
            NodeKind::File => seed.write_file(&to, &vfs.read_file(&from)?)?,
        }
    }
    Ok(())
}

/// Human-readable current mount state for the terminal and About window.
pub fn storage_description() -> String {
    with(|vfs| {
        if vfs.space("/home").is_ok_and(|space| space.persistent) {
            String::from("Persistent /home on virtio disk; /etc and /tmp are volatile")
        } else {
            String::from("Volatile RAM filesystems; persistent data disk unavailable")
        }
    })
}
