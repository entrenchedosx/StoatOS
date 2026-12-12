//! The kernel's virtual file system.
//!
//! * `/` is a RAM filesystem populated at boot from the Limine `initramfs.tar`
//!   module. `/home` is shadowed by a persistent data-disk mount when available.
//! * `/sys` is a read-only filesystem whose files are generated from live kernel state.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;

use stoat_vfs::cowfs;
use stoat_vfs::genfs::GeneratedFs;
use stoat_vfs::ramfs::RamFs;
use stoat_vfs::{FileSystem, Metadata, NodeKind, Vfs, VfsError, tar};

use crate::memory::page_cache::{self, CacheId};
use crate::sync::{KMutex, Once};
use crate::sysinfo;

/// A sleeping mutex, not a spin lock: a file operation can wait on the disk, and
/// other threads must keep running (and queue behind it) while it does.
static VFS: Once<KMutex<Vfs>> = Once::new();
static MOUNT_TEXT: Once<String> = Once::new();
static STORAGE_TEXT: Once<String> = Once::new();

/// Directories every system has, whether or not the initramfs provides them.
const STANDARD_DIRS: [&str; 6] = ["/tmp", "/etc", "/home", "/home/stoat", "/home/stoat/Desktop", "/usr"];

/// Largest executable the initramfs may carry once decompressed (a sanity bound,
/// not a quota). Large-payload test images carry the genuine SpiderMonkey shell;
/// the 128 MiB product image still keeps to its own boot-module budget.
const MAX_MEMBER_BYTES: usize = 64 * 1024 * 1024;

/// Total decompressed size allowed for all `*.z` members together.
const MAX_INFLATED_TOTAL_BYTES: usize = 256 * 1024 * 1024;

/// Builds the root filesystem and mounts `/sys`. Requires the heap.
/// Returns the number of files unpacked from the initramfs.
///
/// `browser_package` is the release's compressed Browser module, carried on
/// the EFI system partition beside (not inside) the initramfs. It is staged on
/// the persistent volume here, before the bootloader's memory is reclaimed; the
/// provisioning pass then installs it through StoatPKG on volumes that predate
/// Browser becoming a disk package. A failure to stage is logged and leaves the
/// next boot to retry: it must not make the desktop unbootable.
pub fn init(initramfs: Option<&[u8]>, browser_package: Option<&[u8]>) -> usize {
    let mut root = RamFs::new();
    let mut files = 0;
    if let Some(archive) = initramfs {
        crate::accounting::INITRAMFS_BYTES.store(archive.len() as u64, core::sync::atomic::Ordering::Relaxed);
    }
    match initramfs {
        Some(archive) => match tar::unpack_with(
            archive,
            &mut root,
            Some(tar::InflateLimits { member_bytes: MAX_MEMBER_BYTES, total_bytes: MAX_INFLATED_TOTAL_BYTES }),
        ) {
            Ok(stats) => {
                files = stats.files;
                // A member that would not inflate is left out, not half-written; say which, so a
                // later "loading bundled userspace ELF" failure points at its cause.
                for (member, reason) in &stats.damaged {
                    crate::log::error!("vfs", "initramfs member {member} skipped: {reason}");
                }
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

    let mut persistent_home = false;
    if let Some(mut device) = crate::drivers::virtio_blk::discover_data() {
        // Exercise the common block-device read path on the virtio data disk
        // before the COW filesystem claims it.
        match crate::drivers::block::inspect_head(&mut device) {
            Ok(head) => crate::log::info!("block", "STOATDATA sector 0 read through common interface: head={head:02x?}"),
            Err(error) => crate::log::warn!("block", "STOATDATA sector 0 inspection failed: {error}"),
        }
        crate::installer::probe(&mut device, "STOATDATA");
        let mut seed = RamFs::new();
        match copy_seed(&vfs, "/home", "/", &mut seed).and_then(|()| cowfs::mount(device, seed)) {
            Ok(mut diskfs) => {
                // Rename the legacy account before the seed merge. The seed
                // already uses the current names, so merging first would create
                // the new home beside the old one and block the directory
                // rename.
                if let Err(error) = stoat_vfs::identity::migrate_default_home(&mut *diskfs) {
                    crate::log::warn!("storage", "home migration paused ({error}); original files are retained under /home");
                }
                // A volume prepared on the host (a fresh install, a validation
                // image) is already formatted, so `cowfs::mount` ignores the
                // seed above. Copy the image's `/home` files the volume does not
                // have yet, before provisioning marks the volume as set up.
                // Existing files are never replaced, so migrated settings win.
                if diskfs.metadata("/.stoatos/desktop-provisioned").is_err()
                    && let Err(error) = merge_seed(&vfs, "/home", "", &mut *diskfs)
                {
                    crate::log::warn!("storage", "/home seed merge incomplete: {error}");
                }
                let kind = String::from(diskfs.name());
                let capacity = diskfs.space().expect("mounted disk capacity").total_bytes;
                vfs.mount("/home", diskfs).expect("mounting persistent /home");
                persistent_home = true;
                crate::log::info!("storage", "persistent /home mounted ({kind}, {capacity} bytes); synchronous flush on mutation");
            }
            Err(e) => crate::log::error!("storage", "persistent /home mount failed: {e}; home is VOLATILE this boot"),
        }
    } else {
        crate::log::warn!("storage", "STOATDATA disk unavailable; home is VOLATILE this boot");
    }

    if persistent_home {
        stage_browser_package(&mut vfs, browser_package);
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
        .with_file("install", crate::installer::report_text)
        .with_file("block", crate::drivers::block::report_text)
        .with_file("usb", crate::drivers::xhci::report_text)
        // The mixer state and the driver's counters, so an audio problem is
        // inspectable from the guest (`cat /sys/audio`) without a debugger.
        .with_file("audio", || alloc::format!("{}{}", crate::audio::summary(), crate::drivers::ac97::status_text()))
        .with_file("storage", || {
            let mut text = STORAGE_TEXT.expect("storage text").clone();
            text.push_str(&crate::drivers::virtio_blk::io_stats_text());
            text.push_str(&crate::drivers::ahci::stats_text());
            text.push_str(&crate::drivers::nvme::stats_text());
            text.push_str(&crate::drivers::block::report_text());
            text.push_str(&crate::pci::storage_probe_text());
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
        .with_file("cpu", crate::arch::smp::report_text)
        .with_file("display", sysinfo::display_text)
        .with_file("boot", sysinfo::boot_text)
        .with_file("memmap", sysinfo::memmap_text)
        .with_file("acpi", crate::acpi::report_text)
        .with_file("pci", crate::pci::report_text)
        .with_file("net", crate::net::config_text)
        .with_file("interrupts", sysinfo::interrupts_text)
        .with_file("render", sysinfo::render_text)
        .with_file("gui", crate::gui::status_text)
        .with_file("memory", sysinfo::memory_report_text)
        .with_file("latency", crate::latency::report)
        // Executable loader cost, separate from the program's own start-up and
        // from the desktop's composition of its first window.
        .with_file("spawn", crate::process::loader_report)
        .with_file("pagecache", crate::memory::page_cache::stats_text)
        .with_file("random", crate::random::status_text)
        .with_file("files", crate::process::files_text)
        .with_file("sandbox", crate::process::sandbox_text)
        .with_file("selftest", crate::sysinfo::selftest_text)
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
    for path in ["/sys/acpi", "/sys/pci", "/sys/net", "/sys/install", "/sys/block", "/sys/usb", "/sys/audio", "/sys/interrupts", "/sys/cpu"]
    {
        match vfs.read_file(path) {
            Ok(bytes) => crate::log::info!("sysfs", "{path}: {} bytes readable", bytes.len()),
            Err(error) => crate::log::error!("sysfs", "{path}: {error}"),
        }
    }

    for line in crate::drivers::block::report_text().lines() {
        crate::log::info!("block", "{line}");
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

/// Reads through the page cache when the file is already cached. A cache miss
/// goes straight to the filesystem; ordinary reads do not populate the cache,
/// so executables and one-shot files do not consume cache frames.
/// The publishers whose signatures the package installer accepts, read from the
/// initramfs trust file. An absent, unreadable or malformed file trusts nobody:
/// installation then refuses every package instead of silently weakening the
/// policy. Computed outside [`with`], so callers must not hold the VFS lock.
pub fn trusted_publishers() -> stoat_pkg::TrustedPublishers {
    let bytes = match with(|vfs| vfs.read_file(stoat_pkg::TRUST_FILE)) {
        Ok(bytes) => bytes,
        Err(error) => {
            crate::log::warn!("pkg", "no trusted publishers ({}: {error}); package installation is disabled", stoat_pkg::TRUST_FILE);
            return stoat_pkg::TrustedPublishers::new();
        }
    };
    let parsed = core::str::from_utf8(&bytes).map_err(|_| String::from("not UTF-8")).and_then(stoat_pkg::TrustedPublishers::parse);
    match parsed {
        Ok(trust) => {
            crate::log::info!("pkg", "trusted publishers: {}", trust.len());
            trust
        }
        Err(error) => {
            crate::log::error!("pkg", "{} is invalid ({error}); package installation is disabled", stoat_pkg::TRUST_FILE);
            stoat_pkg::TrustedPublishers::new()
        }
    }
}

pub fn read_at(path: &str, output: &mut [u8], offset: u64) -> stoat_vfs::Result<usize> {
    if let Some(id) = page_cache::id_for_path(path)
        && let Some(count) = page_cache::read(id, output, offset)
    {
        return Ok(count);
    }
    page_cache::note_miss();
    with(|vfs| vfs.read_at(path, output, offset))
}

/// Writes through the VFS and updates a cached image in place. The VFS write is
/// authoritative for persistence; the cache update makes the change visible to
/// existing shared mappings and subsequent reads.
pub fn write_at(path: &str, data: &[u8], offset: u64) -> stoat_vfs::Result<usize> {
    let written = with(|vfs| vfs.write_at(path, data, offset))?;
    if let Some(id) = page_cache::id_for_path(path)
        && page_cache::write(id, &data[..written], offset).is_none()
    {
        return Err(VfsError::NoSpace);
    }
    Ok(written)
}

pub fn write_file(path: &str, data: &[u8]) -> stoat_vfs::Result<()> {
    with(|vfs| vfs.write_file(path, data))?;
    if let Some(id) = page_cache::id_for_path(path)
        && !page_cache::replace(id, data)
    {
        return Err(VfsError::NoSpace);
    }
    Ok(())
}

pub fn truncate(path: &str, size: u64) -> stoat_vfs::Result<()> {
    let id = page_cache::id_for_path(path);
    // Freeing a cache frame that a live PTE still references would turn the
    // next user access into a use-after-free, so a mapped file is refused. The
    // claim also stops a mapping from appearing while the filesystem works: a
    // plain "is it mapped?" check followed by the change left a window in which
    // the cache kept pages and a stale size after the file had shrunk.
    if let Some(cache) = id
        && !page_cache::begin_exclusive(cache)
    {
        return Err(VfsError::Busy);
    }
    let result = with(|vfs| vfs.truncate(path, size));
    if let Some(cache) = id {
        if result.is_ok() {
            // The claim guarantees no mapping, so this cannot refuse.
            let truncated = page_cache::truncate(cache, size);
            debug_assert!(truncated, "claimed file still mapped");
        }
        page_cache::end_exclusive(cache);
    }
    result
}

pub fn remove(path: &str) -> stoat_vfs::Result<()> {
    let id = page_cache::id_for_path(path);
    // The cache has no inode identity separate from the name. Keeping the
    // name while a mapping is live prevents a later file at the same path
    // from aliasing the old cache frames; the claim keeps it that way while
    // the filesystem removes the file.
    if let Some(id) = id
        && !page_cache::begin_exclusive(id)
    {
        return Err(VfsError::Busy);
    }
    let result = with(|vfs| vfs.remove(path));
    if result.is_ok() {
        page_cache::invalidate_path(path);
    }
    if let Some(id) = id {
        page_cache::end_exclusive(id);
    }
    result
}

pub fn rename(old: &str, new: &str) -> stoat_vfs::Result<()> {
    let mut claimed = [None, None];
    for (slot, path) in [old, new].into_iter().enumerate() {
        if slot == 1 && old == new {
            continue;
        }
        if let Some(id) = page_cache::id_for_path(path) {
            if !page_cache::begin_exclusive(id) {
                for id in claimed.into_iter().flatten() {
                    page_cache::end_exclusive(id);
                }
                return Err(VfsError::Busy);
            }
            claimed[slot] = Some(id);
        }
    }
    let result = with(|vfs| vfs.rename(old, new));
    if result.is_ok() {
        page_cache::invalidate_path(new);
        page_cache::rename_path(old, new);
    }
    for id in claimed.into_iter().flatten() {
        page_cache::end_exclusive(id);
    }
    result
}

pub fn metadata(path: &str) -> stoat_vfs::Result<Metadata> {
    let mut metadata = with(|vfs| vfs.metadata(path))?;
    if let Some(id) = page_cache::id_for_path(path)
        && let Some(size) = page_cache::size(id)
    {
        metadata.size = size;
    }
    Ok(metadata)
}

/// Largest decompressed package the release module may stage. The Browser
/// package is a few MiB; the bound rejects a corrupt or hostile module before
/// it can allocate without limit.
const MAX_BROWSER_PACKAGE_BYTES: usize = 16 * 1024 * 1024;
const BROWSER_PACKAGE_FILE: &str = "/home/.stoatos/packages/stoat-browser-1.0.0.sapp";
const BROWSER_PROVISIONED: &str = "/home/.stoatos/browser-provisioned";

/// Copies the release's signed Browser package from the compressed Limine
/// module into the persistent StoatPKG staging directory. The module is on the
/// ESP, so this is a disk-to-disk install input; it is never added to the
/// initramfs. Replays are cheap: once the volume has recorded the Browser
/// provisioning pass, the module is not decompressed or written again.
fn stage_browser_package(vfs: &mut Vfs, archive: Option<&[u8]>) {
    let Some(archive) = archive else { return };
    if vfs.metadata(BROWSER_PROVISIONED).is_ok() {
        return;
    }
    if vfs.metadata(BROWSER_PACKAGE_FILE).is_ok() {
        return;
    }
    let package = match tar::inflate_zlib(archive, MAX_BROWSER_PACKAGE_BYTES) {
        Ok(bytes) => bytes,
        Err(error) => {
            crate::log::error!("provision", "release Browser package module is corrupt ({error}); it will not be staged");
            return;
        }
    };
    if let Err(error) = vfs.create_dir_all("/home/.stoatos/packages") {
        crate::log::warn!("provision", "cannot create the package staging directory: {error}");
        return;
    }
    match vfs.write_file(BROWSER_PACKAGE_FILE, &package) {
        Ok(()) => crate::log::info!(
            "provision",
            "staged release Browser package on persistent storage ({} bytes from a {}-byte disk module)",
            package.len(),
            archive.len()
        ),
        Err(error) => crate::log::warn!("provision", "cannot stage the release Browser package: {error}"),
    }
}

/// Loads a regular file into the page cache for a shared mapping. The whole
/// file is loaded once; mappings then fault individual cache pages without
/// touching the filesystem.
pub fn load_shared(path: &str) -> stoat_vfs::Result<CacheId> {
    if let Some(id) = page_cache::id_for_path(path) {
        return Ok(id);
    }
    let bytes = with(|vfs| vfs.read_file(path))?;
    page_cache::install(path, &bytes).ok_or(VfsError::NoSpace)
}

/// Writes dirty cache pages in `[start_page, start_page + count)` back through
/// the VFS. A page is marked clean only after its write succeeds.
pub fn flush_cache(id: CacheId, start_page: usize, count: usize) -> stoat_vfs::Result<()> {
    let Some(path) = page_cache::path(id) else { return Ok(()) };
    // A missing snapshot is never reported as a successful sync: the cache
    // failed to allocate the bounded copy needed for writeback. The caller
    // must keep the pages dirty and return ENOSPC to userspace.
    let Some(pages) = page_cache::flush_snapshot(id, start_page, count) else { return Err(VfsError::NoSpace) };
    for page in &pages {
        with(|vfs| vfs.write_at(&path, &page.bytes, page.offset))?;
    }
    page_cache::mark_flushed(id, &pages);
    Ok(())
}

pub fn fsync_path(path: &str) -> stoat_vfs::Result<()> {
    if let Some(id) = page_cache::id_for_path(path) {
        let pages = page_cache::pages(id).unwrap_or(0);
        flush_cache(id, 0, pages)?;
    }
    with(|vfs| vfs.sync())
}

fn copy_seed(vfs: &Vfs, source: &str, target: &str, seed: &mut RamFs) -> stoat_vfs::Result<()> {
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

/// Copies every initramfs `/home` entry that `dest` does not already have.
/// Used when a volume arrives already formatted, which is how a fresh
/// installation receives the image's home files without overwriting anything
/// the user owns.
fn merge_seed(vfs: &Vfs, source: &str, target: &str, dest: &mut dyn FileSystem) -> stoat_vfs::Result<()> {
    for entry in vfs.read_dir(source)? {
        let from = format!("{source}/{}", entry.name);
        let to = if target.is_empty() { format!("/{}", entry.name) } else { format!("{target}/{}", entry.name) };
        match entry.kind {
            NodeKind::Directory => {
                if dest.metadata(&to).is_err() {
                    dest.create_dir(&to)?;
                }
                merge_seed(vfs, &from, &to, dest)?;
            }
            NodeKind::File => {
                if dest.metadata(&to).is_err() {
                    dest.write_file(&to, &vfs.read_file(&from)?)?;
                }
            }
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
