//! Boot image construction: initramfs archive, FAT32 EFI system partition and
//! a GPT-partitioned disk image around it.
//!
//! The output is a plain disk image that boots under UEFI (QEMU+OVMF, or a USB
//! stick on real hardware): `\EFI\BOOT\BOOTX64.EFI` is Limine, which reads
//! `\EFI\BOOT\limine.conf` and loads `\boot\stoatos.elf` plus the initramfs.

use std::io::{Cursor, Write};
use std::path::Path;

use stoat_vfs::FileSystem;
use stoat_vfs::tar;

use crate::util::{Result, err};

const SECTOR: usize = 512;
/// New volumes have enough room for large user documents. Existing volumes
/// remain their original size and are never reformatted or extended here.
const DATA_IMAGE_BYTES: u64 = 128 * 1024 * 1024;
/// Partition starts at 1 MiB, the conventional alignment.
const PARTITION_START_LBA: u64 = 2048;
const GPT_ENTRY_COUNT: usize = 128;
const GPT_ENTRY_SIZE: usize = 128;
const GPT_ENTRY_SECTORS: u64 = (GPT_ENTRY_COUNT * GPT_ENTRY_SIZE / SECTOR) as u64;

/// EFI System Partition type GUID C12A7328-F81F-11D2-BA4B-00A0C93EC93B.
const ESP_TYPE_GUID: [u8; 16] = guid(0xC12A7328, 0xF81F, 0x11D2, [0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B]);
/// Fixed GUIDs keep the image byte-for-byte reproducible.
const DISK_GUID: [u8; 16] = guid(0x7469_6765, 0x724F, 0x5300, [0x44, 0x49, 0x53, 0x4B, 0x00, 0x00, 0x00, 0x01]);
const PARTITION_GUID: [u8; 16] = guid(0x7469_6765, 0x724F, 0x5300, [0x45, 0x53, 0x50, 0x00, 0x00, 0x00, 0x00, 0x01]);

/// GUIDs are stored mixed-endian: the first three fields little-endian.
const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> [u8; 16] {
    let a = a.to_le_bytes();
    let b = b.to_le_bytes();
    let c = c.to_le_bytes();
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]
}

/// CRC-32 (IEEE 802.3), as used by GPT.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// Programs at least this large are stored zlib-compressed in the initramfs (as `<name>.z`) and
/// inflated by the kernel one at a time when it unpacks the archive. This keeps the boot module
/// small enough for a 128 MiB guest (docs/BOOT_MEMORY.md).
const COMPRESS_FROM_BYTES: usize = 1024;

fn deflate(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(data).expect("writing to memory");
    encoder.finish().expect("finishing an in-memory stream")
}

/// The size a program occupies in the initramfs.
pub fn packed_len(path: &str, data: &[u8]) -> usize {
    if path.ends_with(".elf") && data.len() >= COMPRESS_FROM_BYTES { deflate(data).len() } else { data.len() }
}

/// Packs every file below `dir` into a ustar archive (sorted, so deterministic). Executables
/// go in compressed (see [`COMPRESS_FROM_BYTES`]).
pub fn build_initramfs(dir: &Path, apps: &[(String, Vec<u8>)], extra_files: &[(String, Vec<u8>)]) -> Result<Vec<u8>> {
    let mut builder = tar::Builder::new();
    walk(dir, dir, &mut builder)?;
    for (path, data) in apps {
        if path.ends_with(".elf") && data.len() >= COMPRESS_FROM_BYTES {
            builder.add_file(&format!("{path}{}", tar::COMPRESSED_SUFFIX), 0o755, &deflate(data)).map_err(|e| format!("{path}: {e}"))?;
        } else {
            builder.add_file(path, 0o755, data).map_err(|e| format!("{path}: {e}"))?;
        }
    }
    for (path, data) in extra_files {
        // Seed documents and test fixtures are data, not programs, but they
        // still count in the 128 MiB boot module. Pack the compressible ones
        // with the same `.z` convention the kernel already unpacks for ELFs.
        // The real path is restored by `tar::unpack_with`, so the guest sees
        // exactly the file the caller supplied.
        // `bootlimit` deliberately pads an image with this member to reach an
        // exact initramfs size. Compressing it would undo the padding and make
        // the memory-layout check meaningless.
        let test_pad = path == "/usr/share/boot-pad.bin";
        let (member, packed) = if !test_pad && data.len() >= 1024 && !path.ends_with(tar::COMPRESSED_SUFFIX) {
            let compressed = deflate(data);
            if compressed.len() + 64 < data.len() {
                (format!("{path}{}", tar::COMPRESSED_SUFFIX), compressed)
            } else {
                (path.clone(), data.clone())
            }
        } else {
            (path.clone(), data.clone())
        };
        builder.add_file(&member, 0o644, &packed).map_err(|e| format!("{member}: {e}"))?;
    }
    let archive = builder.finish().map_err(|e| format!("building the initramfs archive: {e}"))?;
    verify_round_trip(&archive, apps, extra_files)?;
    Ok(archive)
}

/// Unpacks the finished archive with the kernel's own unpacker and compares every program and
/// extra file with its source bytes. A packing or decompression defect fails the image build,
/// not a boot.
fn verify_round_trip(archive: &[u8], apps: &[(String, Vec<u8>)], extra_files: &[(String, Vec<u8>)]) -> Result<()> {
    use stoat_vfs::FileSystem;
    let mut fs = stoat_vfs::ramfs::RamFs::new();
    // Mirror the kernel's bounds. Large-payload test images (the separate
    // SpiderMonkey shell image) are allowed a bigger member than the product
    // image, which never carries it.
    let limits = if crate::LARGE_PAYLOAD_OK.load(std::sync::atomic::Ordering::Relaxed) {
        tar::InflateLimits { member_bytes: 64 << 20, total_bytes: 256 << 20 }
    } else {
        tar::InflateLimits { member_bytes: 16 << 20, total_bytes: 64 << 20 }
    };
    let stats = tar::unpack_with(archive, &mut fs, Some(limits)).map_err(|e| format!("initramfs does not unpack: {e}"))?;
    if let Some((member, reason)) = stats.damaged.first()
        && !crate::ALLOW_DAMAGED_MEMBERS.load(std::sync::atomic::Ordering::Relaxed)
    {
        return err(format!("initramfs member {member} does not inflate: {reason}"));
    }
    for (path, data) in apps.iter().chain(extra_files) {
        // A member that was deliberately packed damaged (bootlimit) is not expected back.
        if stats.damaged.iter().any(|(member, _)| member == path) {
            continue;
        }
        let back = fs.read_file(path).map_err(|e| format!("{path} missing after unpacking: {e}"))?;
        if back != *data {
            return err(format!("{path} differs after the initramfs round trip ({} bytes in, {} out)", data.len(), back.len()));
        }
    }
    Ok(())
}

/// Creates an empty writable disk once. Existing content is never truncated,
/// even when rebuilding the boot image or changing between debug and release.
pub fn ensure_data_image(path: &Path) -> Result<()> {
    ensure_data_image_mib(path, (DATA_IMAGE_BYTES / (1024 * 1024)) as u32)
}

pub fn ensure_data_image_mib(path: &Path, size_mib: u32) -> Result<()> {
    if path.exists() {
        let len = std::fs::metadata(path)?.len();
        if len < 4 * 1024 * 1024 || !len.is_multiple_of(512) {
            return err(format!("data disk {} must be >=4 MiB and sector aligned", path.display()));
        }
        return Ok(());
    }
    create_data_volume(path, size_mib, &[])
}

/// Creates a fixture volume that represents an installation made by the
/// previous release: the optional desktop set contains Help, Calculator and
/// About, but not Browser, and the user already has documents, settings and an
/// installed repository application. The fixture is deliberately created from
/// the same signed packages and COWFS format the guest uses; only the Browser
/// package and installation are absent.
///
/// This is an upgrade input, not a fresh-install input, and exists so the
/// upgrade gate can prove the shipped release repairs a volume created before
/// Browser became a disk package. It never invokes the kernel or writes the
/// boot image.
pub fn create_preupgrade_data_volume(path: &Path) -> Result<()> {
    if path.exists() {
        return err(format!("pre-upgrade fixture {} already exists", path.display()));
    }
    let file = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
    file.set_len(128 * 1024 * 1024)?;
    file.sync_all()?;
    drop(file);

    let mut seed = stoat_vfs::ramfs::RamFs::new();
    seed_tree(&mut seed, &crate::util::repo_root().join("assets/initramfs/home"), "")?;
    seed_dir(&mut seed, "/.stoatos/packages")?;
    let mut staged = Vec::new();
    for id in ["stoat-help", "stoat-calculator", "stoat-about"] {
        let app = crate::desktoppkgs::APPS.iter().find(|app| app.id == id).ok_or("known optional application")?;
        let package = crate::desktoppkgs::package(app, crate::desktoppkgs::profile_release(), crate::desktoppkgs::VERSION)?;
        seed.write_file(&format!("/.stoatos/packages/{}", package.file), &package.bytes)
            .map_err(|error| format!("seeding {}: {error}", package.file))?;
        staged.push(package.bytes);
    }
    // The marker records that this older installation already ran the desktop
    // provisioning pass. A current boot must not mistake it for a fresh volume
    // and merge the current seed or rerun that pass; it has to notice the one
    // missing package instead.
    seed.write_file(
        "/.stoatos/desktop-provisioned",
        b"# StoatOS desktop applications provisioning\ninstalled=3 failed=0\n",
    )
    .map_err(|error| format!("seeding the pre-upgrade marker: {error}"))?;

    let repository = crate::desktoppkgs::repository(crate::desktoppkgs::profile_release())?;
    seed_dir(&mut seed, "/.stoatos/repository")?;
    seed_dir(&mut seed, "/.stoatos/repository/packages")?;
    let mut code = None;
    for (name, bytes) in &repository {
        let target = format!("/.stoatos/repository/{name}");
        if let Some(parent) = target.rsplit_once('/').map(|(parent, _)| parent) {
            seed_dir(&mut seed, parent)?;
        }
        seed.write_file(&target, bytes).map_err(|error| format!("seeding {target}: {error}"))?;
        if name.ends_with("stoatcode-1.0.0.sapp") {
            code = Some(bytes.clone());
        }
    }

    // User documents and settings are seeded beside the package store, so they
    // are present before Browser is ever installed and must still be there
    // after the upgrade.
    seed_dir(&mut seed, "/stoat/Documents")?;
    seed.write_file("/stoat/Documents/legacy-notes.txt", b"notes from the previous installation\n")
        .map_err(|error| format!("seeding the legacy document: {error}"))?;
    seed.write_file(
        "/stoat/stoat-desktop.conf",
        b"# StoatOS desktop settings\nappearance-version=1\naccent=4\nlight=true\nreduce_motion=true\n",
    )
    .map_err(|error| format!("seeding the legacy settings: {error}"))?;

    let file = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
    let disk = stoat_vfs::cowfs::mount(FileDisk { file }, seed).map_err(|error| format!("preparing {}: {error}", path.display()))?;
    let mut vfs = stoat_vfs::Vfs::new();
    vfs.mount("/", Box::new(stoat_vfs::ramfs::RamFs::new()))
        .map_err(|error| format!("mounting the fixture root: {error}"))?;
    vfs.create_dir_all("/home").map_err(|error| format!("creating the fixture mount point: {error}"))?;
    vfs.mount("/home", disk).map_err(|error| format!("mounting {}: {error}", path.display()))?;
    let trust = stoat_pkg::TrustedPublishers::parse(&String::from_utf8_lossy(&crate::desktoppkgs::trust_resource()?.1))
        .map_err(|error| format!("parsing the fixture trust list: {error}"))?;
    let code = code.ok_or("the repository did not build Code 1.0.0")?;
    let parsed = stoat_pkg::parse(&code, (stoat_protocol::abi::ABI_MAJOR, stoat_protocol::abi::ABI_MINOR))
        .map_err(|error| format!("parsing Code 1.0.0: {error}"))?;
    stoat_pkg::install(&mut vfs, &parsed, stoat_pkg::Replace::Newer, 0, &trust)
        .map_err(|error| format!("installing the legacy Code application: {error}"))?;
    drop(vfs);

    println!(
        "created pre-upgrade fixture {}: {} desktop packages (Browser absent), Code 1.0.0 installed, user document and settings present",
        path.display(),
        staged.len()
    );
    Ok(())
}

/// Creates a brand-new writable volume and writes the optional application
/// packages onto it. `extra` adds more files under `/.stoatos`, which is how a
/// gate hands the guest an update it can install later.
///
/// The path must not exist: an existing volume is never reformatted, truncated
/// or seeded over.
pub fn create_data_volume(path: &Path, size_mib: u32, extra: &[(String, Vec<u8>)]) -> Result<()> {
    if !(4..=1024).contains(&size_mib) {
        return err("new data disk size must be between 4 and 1024 MiB");
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| format!("cannot create the data disk {}: {error}", path.display()))?;
    file.set_len(u64::from(size_mib) * 1024 * 1024)?;
    file.sync_all()?;
    drop(file);
    println!("created {size_mib} MiB writable disk {}", path.display());
    provision_new_volume(path, extra)
}

/// Writes the optional desktop application packages, and the `/home` seed the
/// kernel would copy into a blank volume, onto a volume this call just created.
///
/// This is the provisioning step the boot image relies on: the composition
/// leaves Help, Calculator and About out of `/bin`, so a fresh installation has
/// to receive their signed packages from its own disk and install them through
/// StoatPKG. An existing volume is never touched.
fn provision_new_volume(path: &Path, extra: &[(String, Vec<u8>)]) -> Result<()> {
    // Unit tests create throwaway disks; building the userspace inside a test
    // binary would recursively invoke cargo.
    if cfg!(test) {
        return Ok(());
    }
    let packages = crate::desktoppkgs::packages(crate::desktoppkgs::profile_release(), crate::desktoppkgs::VERSION)?;
    let mut seed = stoat_vfs::ramfs::RamFs::new();
    seed_tree(&mut seed, &crate::util::repo_root().join("assets/initramfs/home"), "")?;
    // Outside `/home/stoat`: the packages are system provisioning input, not
    // user documents, and the user's home listing must stay as it was.
    seed_dir(&mut seed, "/.stoatos/packages")?;
    for package in &packages {
        seed.write_file(&format!("/.stoatos/packages/{}", package.file), &package.bytes)
            .map_err(|error| format!("seeding {}: {error}", package.file))?;
    }
    // The signed persistent repository: the catalogue and the real Code
    // archives, on writable storage rather than in the boot image. The first
    // boot does not install these; a running desktop can.
    let repository = crate::desktoppkgs::repository(crate::desktoppkgs::profile_release())?;
    seed_dir(&mut seed, "/.stoatos/repository")?;
    seed_dir(&mut seed, "/.stoatos/repository/packages")?;
    for (name, bytes) in &repository {
        let target = format!("/.stoatos/repository/{name}");
        if let Some(parent) = target.rsplit_once('/').map(|(parent, _)| parent) {
            seed_dir(&mut seed, parent)?;
        }
        seed.write_file(&target, bytes).map_err(|error| format!("seeding {target}: {error}"))?;
    }
    for (name, bytes) in extra {
        let target = format!("/.stoatos/{name}");
        if let Some(parent) = target.rsplit_once('/').map(|(parent, _)| parent) {
            seed_dir(&mut seed, parent)?;
        }
        seed.write_file(&target, bytes).map_err(|error| format!("seeding {target}: {error}"))?;
    }
    println!(
        "seeded {} optional application package(s) and a {}-file persistent repository onto {}",
        packages.len(),
        repository.len(),
        path.display()
    );
    let file = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
    let mounted = stoat_vfs::cowfs::mount(FileDisk { file }, seed).map_err(|error| format!("preparing {}: {error}", path.display()))?;
    drop(mounted);
    Ok(())
}

/// Creates every component of `path` in the seed, because `create_dir` does not
/// create parents.
pub(crate) fn seed_dir(seed: &mut stoat_vfs::ramfs::RamFs, path: &str) -> Result<()> {
    let mut so_far = String::new();
    for part in path.split('/').filter(|part| !part.is_empty()) {
        so_far.push('/');
        so_far.push_str(part);
        match seed.create_dir(&so_far) {
            Ok(()) => {}
            Err(stoat_vfs::VfsError::AlreadyExists) => {}
            Err(error) => return err(format!("seeding {so_far}: {error}")),
        }
    }
    Ok(())
}

/// Copies a host directory into the seed, preserving names and order.
pub(crate) fn seed_tree(seed: &mut stoat_vfs::ramfs::RamFs, dir: &Path, prefix: &str) -> Result<()> {
    seed_dir(seed, prefix)?;
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<std::io::Result<_>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let target = format!("{prefix}/{name}");
        if path.is_dir() {
            seed_tree(seed, &path, &target)?;
        } else {
            seed.write_file(&target, &std::fs::read(&path)?).map_err(|error| format!("seeding {target}: {error}"))?;
        }
    }
    Ok(())
}

/// Compresses a release package for the Limine package module. The module is
/// loaded from the EFI system partition, not from the initramfs; keeping it
/// compressed leaves the 128 MiB boot payload comfortably below its measured
/// Limine allocation even though the package expands on disk at install time.
pub fn compress_boot_package(data: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(data)?;
    Ok(encoder.finish()?)
}

pub(crate) struct FileDisk {
    pub file: std::fs::File,
}

impl stoat_vfs::snapshot::BlockDevice for FileDisk {
    fn sector_count(&self) -> u64 {
        self.file.metadata().map(|m| m.len() / 512).unwrap_or(0)
    }

    fn read_sector(&mut self, sector: u64, data: &mut [u8; 512]) -> stoat_vfs::Result<()> {
        use std::io::{Read, Seek, SeekFrom};
        self.file.seek(SeekFrom::Start(sector * 512)).map_err(|_| stoat_vfs::VfsError::Io)?;
        self.file.read_exact(data).map_err(|_| stoat_vfs::VfsError::Io)
    }

    fn write_sector(&mut self, sector: u64, data: &[u8; 512]) -> stoat_vfs::Result<()> {
        use std::io::{Seek, SeekFrom, Write};
        self.file.seek(SeekFrom::Start(sector * 512)).map_err(|_| stoat_vfs::VfsError::Io)?;
        self.file.write_all(data).map_err(|_| stoat_vfs::VfsError::Io)
    }

    /// The guest image is prepared on the host, where a sector-by-sector loop
    /// for an 18 MiB helper is tens of thousands of seeks and writes. Writing
    /// one contiguous run in a single call keeps the same bytes and ordering
    /// while making browser validation start in seconds.
    fn read_sectors(&mut self, sector: u64, data: &mut [u8]) -> stoat_vfs::Result<()> {
        use std::io::{Read, Seek, SeekFrom};
        if !data.len().is_multiple_of(512) {
            return Err(stoat_vfs::VfsError::Io);
        }
        self.file.seek(SeekFrom::Start(sector * 512)).map_err(|_| stoat_vfs::VfsError::Io)?;
        self.file.read_exact(data).map_err(|_| stoat_vfs::VfsError::Io)
    }

    fn write_sectors(&mut self, sector: u64, data: &[u8]) -> stoat_vfs::Result<()> {
        use std::io::{Seek, SeekFrom, Write};
        if !data.len().is_multiple_of(512) {
            return Err(stoat_vfs::VfsError::Io);
        }
        self.file.seek(SeekFrom::Start(sector * 512)).map_err(|_| stoat_vfs::VfsError::Io)?;
        self.file.write_all(data).map_err(|_| stoat_vfs::VfsError::Io)
    }

    fn flush(&mut self) -> stoat_vfs::Result<()> {
        self.file.sync_all().map_err(|_| stoat_vfs::VfsError::Io)
    }
}

fn walk(root: &Path, dir: &Path, builder: &mut tar::Builder) -> Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<std::io::Result<_>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let rel = path.strip_prefix(root)?.to_string_lossy().replace('\\', "/");
        let archive_path = format!("/{rel}");
        if path.is_dir() {
            // Directories are implied by their members: the kernel's unpacker
            // creates every parent before writing a file. Omitting them keeps
            // a 512-byte header per directory out of the boot module.
            walk(root, &path, builder)?;
        } else {
            let data = std::fs::read(&path)?;
            let compressed = deflate(&data);
            let (member, packed) = if data.len() >= 256 && compressed.len() + 64 < data.len() {
                (format!("{archive_path}{}", tar::COMPRESSED_SUFFIX), compressed)
            } else {
                (archive_path, data)
            };
            builder.add_file(&member, 0o644, &packed).map_err(|e| format!("{member}: {e}"))?;
        }
    }
    Ok(())
}

/// Returns the bytes Limine must load, with debug/symbol sections removed.
///
/// ELF section headers and everything outside the `PT_LOAD` segments are not
/// needed to execute the kernel. They are the majority of a debug build, and
/// Limine's loader runs out of memory before the kernel starts on a 128 MiB
/// machine when the unstripped file is large. Keeping the target ELF intact
/// preserves symbolization; only the boot copy is trimmed.
pub fn boot_elf(elf: &[u8]) -> Result<Vec<u8>> {
    const EHDR: usize = 64;
    if elf.len() < EHDR || &elf[..4] != b"\x7fELF" || elf[4] != 2 || elf[5] != 1 {
        return err("kernel is not a little-endian ELF64 file");
    }
    let word = |at: usize| -> u64 { u64::from_le_bytes(elf[at..at + 8].try_into().expect("checked ELF header")) };
    let half = |at: usize| -> u16 { u16::from_le_bytes(elf[at..at + 2].try_into().expect("checked ELF header")) };
    let phoff = usize::try_from(word(32)).map_err(|_| "ELF program header offset is too large")?;
    let phentsize = usize::from(half(54));
    let phnum = usize::from(half(56));
    if phnum == 0 || phentsize < 56 {
        return err("kernel ELF has no loadable program headers");
    }
    let mut end = 0usize;
    for index in 0..phnum {
        let at = phoff.checked_add(index * phentsize).ok_or("ELF program header table overflows")?;
        if at.checked_add(56).is_none_or(|last| last > elf.len()) {
            return err("kernel ELF program header table is truncated");
        }
        if u32::from_le_bytes(elf[at..at + 4].try_into().expect("checked header")) != 1 {
            continue; // PT_NULL or metadata, not loaded into memory
        }
        let offset = usize::try_from(word(at + 8)).map_err(|_| "ELF segment offset is too large")?;
        let size = usize::try_from(word(at + 32)).map_err(|_| "ELF segment size is too large")?;
        end = end.max(offset.checked_add(size).ok_or("ELF segment end overflows")?);
    }
    if end == 0 || end > elf.len() {
        return err("kernel ELF loadable segments are outside the file");
    }
    let mut boot = elf[..end].to_vec();
    // Section headers are optional for execution. A zeroed offset, count and
    // string-table index make the omission explicit and keep tools from
    // following a dangling table past the end of the trimmed file.
    boot[40..48].fill(0);
    boot[58..60].fill(0);
    boot[60..62].fill(0);
    boot[62..64].fill(0);
    Ok(boot)
}

/// A file to place on the EFI system partition.
pub struct EspFile<'a> {
    /// Absolute path on the partition, e.g. `/EFI/BOOT/BOOTX64.EFI`.
    pub path: &'a str,
    pub data: &'a [u8],
}

/// Formats a FAT32 volume of `size_mib` MiB and copies `files` into it.
pub fn build_esp(files: &[EspFile<'_>], size_mib: usize) -> Result<Vec<u8>> {
    let mut volume = Cursor::new(vec![0u8; size_mib * 1024 * 1024]);
    fatfs::format_volume(
        &mut volume,
        fatfs::FormatVolumeOptions::new()
            .fat_type(fatfs::FatType::Fat32)
            .volume_label(*b"STOATOS ESP")
            .volume_id(u32::from_be_bytes(*b"STOA")),
    )?;
    {
        let fs = fatfs::FileSystem::new(&mut volume, fatfs::FsOptions::new())?;
        let root = fs.root_dir();
        for file in files {
            let mut parts: Vec<&str> = file.path.split('/').filter(|p| !p.is_empty()).collect();
            let name = parts.pop().ok_or("empty ESP path")?;
            let mut dir = root.clone();
            for part in parts {
                dir = dir.create_dir(part)?;
            }
            let mut out = dir.create_file(name)?;
            out.truncate()?;
            out.write_all(file.data)?;
            out.flush()?;
        }
    }
    Ok(volume.into_inner())
}

/// Wraps an ESP image into a GPT disk (protective MBR, primary and backup GPT).
pub fn wrap_gpt(esp: &[u8]) -> Result<Vec<u8>> {
    if !esp.len().is_multiple_of(SECTOR) {
        return err("ESP size must be a multiple of the sector size");
    }
    let esp_sectors = (esp.len() / SECTOR) as u64;
    let partition_end = PARTITION_START_LBA + esp_sectors; // exclusive
    // 1 MiB of slack after the partition leaves room for the backup GPT.
    let total_sectors = partition_end + 2048;
    let last_lba = total_sectors - 1;
    let backup_entries_lba = last_lba - GPT_ENTRY_SECTORS;
    let first_usable = 2 + GPT_ENTRY_SECTORS;
    let last_usable = backup_entries_lba - 1;

    let mut disk = vec![0u8; total_sectors as usize * SECTOR];

    // Protective MBR: one 0xEE partition spanning the disk.
    {
        let mbr = &mut disk[..SECTOR];
        mbr[446 + 2] = 0x02; // starting CHS (0,0,2) per convention
        mbr[446 + 4] = 0xEE;
        mbr[446 + 5..446 + 8].copy_from_slice(&[0xFF, 0xFF, 0xFF]);
        mbr[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
        let span = (total_sectors - 1).min(u64::from(u32::MAX)) as u32;
        mbr[446 + 12..446 + 16].copy_from_slice(&span.to_le_bytes());
        mbr[510] = 0x55;
        mbr[511] = 0xAA;
    }

    // One partition entry.
    let mut entries = vec![0u8; GPT_ENTRY_COUNT * GPT_ENTRY_SIZE];
    {
        let e = &mut entries[..GPT_ENTRY_SIZE];
        e[0..16].copy_from_slice(&ESP_TYPE_GUID);
        e[16..32].copy_from_slice(&PARTITION_GUID);
        e[32..40].copy_from_slice(&PARTITION_START_LBA.to_le_bytes());
        e[40..48].copy_from_slice(&(partition_end - 1).to_le_bytes());
        for (i, unit) in "StoatOS EFI System".encode_utf16().enumerate() {
            e[56 + i * 2..58 + i * 2].copy_from_slice(&unit.to_le_bytes());
        }
    }
    let entries_crc = crc32(&entries);

    let header = |my_lba: u64, other_lba: u64, entries_lba: u64| -> [u8; 92] {
        let mut h = [0u8; 92];
        h[0..8].copy_from_slice(b"EFI PART");
        h[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        h[12..16].copy_from_slice(&92u32.to_le_bytes());
        // h[16..20] = header CRC, filled below
        h[24..32].copy_from_slice(&my_lba.to_le_bytes());
        h[32..40].copy_from_slice(&other_lba.to_le_bytes());
        h[40..48].copy_from_slice(&first_usable.to_le_bytes());
        h[48..56].copy_from_slice(&last_usable.to_le_bytes());
        h[56..72].copy_from_slice(&DISK_GUID);
        h[72..80].copy_from_slice(&entries_lba.to_le_bytes());
        h[80..84].copy_from_slice(&(GPT_ENTRY_COUNT as u32).to_le_bytes());
        h[84..88].copy_from_slice(&(GPT_ENTRY_SIZE as u32).to_le_bytes());
        h[88..92].copy_from_slice(&entries_crc.to_le_bytes());
        let crc = crc32(&h);
        h[16..20].copy_from_slice(&crc.to_le_bytes());
        h
    };

    let primary = header(1, last_lba, 2);
    let backup = header(last_lba, 1, backup_entries_lba);
    disk[SECTOR..SECTOR + 92].copy_from_slice(&primary);
    disk[2 * SECTOR..2 * SECTOR + entries.len()].copy_from_slice(&entries);
    let be = backup_entries_lba as usize * SECTOR;
    disk[be..be + entries.len()].copy_from_slice(&entries);
    let bh = last_lba as usize * SECTOR;
    disk[bh..bh + 92].copy_from_slice(&backup);

    let start = PARTITION_START_LBA as usize * SECTOR;
    disk[start..start + esp.len()].copy_from_slice(esp);
    Ok(disk)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn data_disk_creation_preserves_existing_user_bytes() {
        let path = std::env::temp_dir().join(format!(
            "stoatos-data-test-{}-{}.img",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        ensure_data_image(&path).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), DATA_IMAGE_BYTES);
        {
            let mut disk = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            disk.write_all(b"user document survives image rebuild").unwrap();
            disk.sync_all().unwrap();
        }
        ensure_data_image(&path).unwrap();
        let mut marker = [0; 36];
        std::fs::File::open(&path).unwrap().read_exact(&mut marker).unwrap();
        assert_eq!(&marker, b"user document survives image rebuild");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn initramfs_contains_standalone_executable_bytes() {
        let dir = crate::util::repo_root().join("assets/initramfs");
        let elf = b"\x7fELFstandalone userspace program".to_vec();
        let archive = build_initramfs(&dir, &[("/bin/test.elf".into(), elf.clone())], &[]).unwrap();
        let mut fs = stoat_vfs::ramfs::RamFs::with_capacity(4 * 1024 * 1024);
        stoat_vfs::tar::unpack(&archive, &mut fs).unwrap();
        use stoat_vfs::FileSystem;
        assert_eq!(fs.read_file("/bin/test.elf").unwrap(), elf);
    }

    #[test]
    fn large_programs_are_packed_and_round_trip_through_the_kernel_unpacker() {
        use stoat_vfs::FileSystem;
        let dir = crate::util::repo_root().join("assets/initramfs");
        // Compressible and above the threshold, so it is stored as `.z`.
        let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let small = b"ELFsmall".to_vec();
        let archive =
            build_initramfs(&dir, &[("/bin/big.elf".into(), big.clone()), ("/bin/small.elf".into(), small.clone())], &[]).unwrap();
        assert!(archive.len() < big.len() / 2, "the archive must hold the packed form: {} bytes", archive.len());
        assert_eq!(packed_len("/bin/small.elf", &small), small.len());
        // The encoder here is flate2; the decoder is the kernel's own (miniz_oxide), so the two
        // implementations are checked against each other.
        let mut fs = stoat_vfs::ramfs::RamFs::with_capacity(4 * 1024 * 1024);
        let stats =
            tar::unpack_with(&archive, &mut fs, Some(tar::InflateLimits { member_bytes: 16 << 20, total_bytes: 64 << 20 })).unwrap();
        assert!(stats.damaged.is_empty(), "{:?}", stats.damaged);
        assert_eq!(fs.read_file("/bin/big.elf").unwrap(), big);
        assert_eq!(fs.read_file("/bin/small.elf").unwrap(), small);
        assert!(fs.read_file("/bin/big.elf.z").is_err());
    }

    #[test]
    fn crc32_matches_reference_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn guid_mixed_endian_encoding() {
        // C12A7328-F81F-11D2-BA4B-00A0C93EC93B in on-disk byte order.
        assert_eq!(ESP_TYPE_GUID, [0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B]);
    }

    fn small_disk() -> (Vec<u8>, Vec<u8>) {
        let files = [
            EspFile { path: "/EFI/BOOT/BOOTX64.EFI", data: b"efi-binary" },
            EspFile { path: "/boot/stoatos.elf", data: &[0x7F, b'E', b'L', b'F', 1, 2, 3] },
        ];
        let esp = build_esp(&files, 34).unwrap();
        (wrap_gpt(&esp).unwrap(), esp)
    }

    #[test]
    fn gpt_headers_are_valid_and_consistent() {
        let (disk, esp) = small_disk();
        let sectors = disk.len() / SECTOR;
        assert_eq!(&disk[510..512], &[0x55, 0xAA]);

        let read_header = |lba: usize| -> Vec<u8> { disk[lba * SECTOR..lba * SECTOR + 92].to_vec() };
        for (lba, other, entries_lba) in [(1usize, sectors - 1, 2usize), (sectors - 1, 1, sectors - 1 - 32)] {
            let h = read_header(lba);
            assert_eq!(&h[0..8], b"EFI PART");
            let mut zeroed = h.clone();
            zeroed[16..20].fill(0);
            assert_eq!(crc32(&zeroed), u32::from_le_bytes(h[16..20].try_into().unwrap()), "header CRC at LBA {lba}");
            assert_eq!(u64::from_le_bytes(h[24..32].try_into().unwrap()), lba as u64);
            assert_eq!(u64::from_le_bytes(h[32..40].try_into().unwrap()), other as u64);
            assert_eq!(u64::from_le_bytes(h[72..80].try_into().unwrap()), entries_lba as u64);
            let entries = &disk[entries_lba * SECTOR..entries_lba * SECTOR + GPT_ENTRY_COUNT * GPT_ENTRY_SIZE];
            assert_eq!(crc32(entries), u32::from_le_bytes(h[88..92].try_into().unwrap()), "entries CRC");
            let first = u64::from_le_bytes(entries[32..40].try_into().unwrap());
            let last = u64::from_le_bytes(entries[40..48].try_into().unwrap());
            assert_eq!(first, PARTITION_START_LBA);
            assert_eq!((last - first + 1) as usize * SECTOR, esp.len());
            assert_eq!(&entries[0..16], &ESP_TYPE_GUID);
        }
    }

    #[test]
    fn partition_contains_readable_fat_filesystem() {
        let (disk, esp) = small_disk();
        let start = PARTITION_START_LBA as usize * SECTOR;
        assert_eq!(&disk[start..start + esp.len()], &esp[..]);

        let mut volume = Cursor::new(esp);
        let fs = fatfs::FileSystem::new(&mut volume, fatfs::FsOptions::new()).unwrap();
        let mut efi = fs.root_dir().open_dir("EFI").unwrap().open_dir("BOOT").unwrap().open_file("BOOTX64.EFI").unwrap();
        let mut text = String::new();
        efi.read_to_string(&mut text).unwrap();
        assert_eq!(text, "efi-binary");
        assert_eq!(fs.volume_label(), "STOATOS ESP");
        let mut elf = Vec::new();
        fs.root_dir().open_dir("boot").unwrap().open_file("stoatos.elf").unwrap().read_to_end(&mut elf).unwrap();
        assert_eq!(elf, [0x7F, b'E', b'L', b'F', 1, 2, 3]);
    }

    #[test]
    fn images_are_reproducible() {
        let (a, _) = small_disk();
        let (b, _) = small_disk();
        assert!(a == b, "identical inputs must give identical images");
    }
}
