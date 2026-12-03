//! Boot information: issues the Limine requests, validates the responses and
//! distils them into an owned [`BootInfo`] the rest of the kernel can use
//! without touching bootloader structures again.

pub mod limine;

use limine::{
    BaseRevision, BootloaderInfoRequest, DateAtBootRequest, ExecutableAddressRequest, FirmwareTypeRequest, FramebufferRequest, HhdmRequest,
    MemmapRequest, ModuleRequest, RequestsEndMarker, RequestsStartMarker, RsdpRequest, TscFrequencyRequest, memmap_type,
};

use crate::sync::Once;
use stoat_util::fixedstr::FixedString;

/* The bootloader scans the kernel image between the start and end markers. */

#[used]
#[unsafe(link_section = ".limine_requests_start")]
static REQUESTS_START: RequestsStartMarker = RequestsStartMarker::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
static BASE_REVISION: BaseRevision = BaseRevision::new(limine::SUPPORTED_BASE_REVISION);

#[used]
#[unsafe(link_section = ".limine_requests")]
static HHDM: HhdmRequest = HhdmRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
static MEMMAP: MemmapRequest = MemmapRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
static FRAMEBUFFER: FramebufferRequest = FramebufferRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
static EXECUTABLE_ADDRESS: ExecutableAddressRequest = ExecutableAddressRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
static RSDP: RsdpRequest = RsdpRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
static MP: limine::MpRequest = limine::MpRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
static CMDLINE: limine::CmdlineRequest = limine::CmdlineRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
static MODULES: ModuleRequest = ModuleRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
static BOOTLOADER_INFO: BootloaderInfoRequest = BootloaderInfoRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
static FIRMWARE_TYPE: FirmwareTypeRequest = FirmwareTypeRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
static DATE_AT_BOOT: DateAtBootRequest = DateAtBootRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
static TSC_FREQUENCY: TscFrequencyRequest = TscFrequencyRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests_end")]
static REQUESTS_END: RequestsEndMarker = RequestsEndMarker::new();

/// Maximum number of memory-map entries retained.
pub const MAX_MEMORY_REGIONS: usize = 256;

/// Classification of a memory-map region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionKind {
    Usable,
    Reserved,
    AcpiReclaimable,
    AcpiNvs,
    BadMemory,
    BootloaderReclaimable,
    ExecutableAndModules,
    Framebuffer,
    ReservedMapped,
    Unknown(u64),
}

impl RegionKind {
    fn from_raw(raw: u64) -> Self {
        match raw {
            memmap_type::USABLE => Self::Usable,
            memmap_type::RESERVED => Self::Reserved,
            memmap_type::ACPI_RECLAIMABLE => Self::AcpiReclaimable,
            memmap_type::ACPI_NVS => Self::AcpiNvs,
            memmap_type::BAD_MEMORY => Self::BadMemory,
            memmap_type::BOOTLOADER_RECLAIMABLE => Self::BootloaderReclaimable,
            memmap_type::EXECUTABLE_AND_MODULES => Self::ExecutableAndModules,
            memmap_type::FRAMEBUFFER => Self::Framebuffer,
            memmap_type::RESERVED_MAPPED => Self::ReservedMapped,
            other => Self::Unknown(other),
        }
    }

    /// Short human-readable name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Usable => "usable",
            Self::Reserved => "reserved",
            Self::AcpiReclaimable => "acpi-reclaimable",
            Self::AcpiNvs => "acpi-nvs",
            Self::BadMemory => "bad-memory",
            Self::BootloaderReclaimable => "bootloader",
            Self::ExecutableAndModules => "kernel+modules",
            Self::Framebuffer => "framebuffer",
            Self::ReservedMapped => "reserved-mapped",
            Self::Unknown(_) => "unknown",
        }
    }
}

/// One physical memory region.
#[derive(Debug, Clone, Copy)]
pub struct MemoryRegion {
    pub base: u64,
    pub length: u64,
    pub kind: RegionKind,
}

impl MemoryRegion {
    /// First address past the region (saturating).
    pub fn end(&self) -> u64 {
        self.base.saturating_add(self.length)
    }
}

/// Owned copy of the bootloader's physical memory map.
pub struct MemoryMap {
    regions: [MemoryRegion; MAX_MEMORY_REGIONS],
    len: usize,
    truncated: bool,
}

impl MemoryMap {
    /// The retained regions, sorted by base address.
    pub fn regions(&self) -> &[MemoryRegion] {
        &self.regions[..self.len]
    }

    /// Whether the firmware reported more entries than could be retained.
    pub fn was_truncated(&self) -> bool {
        self.truncated
    }
}

/// Channel position within a framebuffer pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelLayout {
    pub size: u8,
    pub shift: u8,
}

/// Description of the boot framebuffer.
#[derive(Debug, Clone, Copy)]
pub struct FramebufferInfo {
    /// Virtual (HHDM) address of the first pixel as reported by Limine.
    pub address: u64,
    pub width: usize,
    pub height: usize,
    /// Bytes per scan line.
    pub pitch: usize,
    pub bits_per_pixel: u16,
    pub red: ChannelLayout,
    pub green: ChannelLayout,
    pub blue: ChannelLayout,
}

impl FramebufferInfo {
    /// Total size in bytes of the visible framebuffer memory.
    pub fn byte_len(&self) -> usize {
        self.pitch * self.height
    }
}

/// Firmware the machine booted with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirmwareType {
    X86Bios,
    Efi32,
    Efi64,
    Other(u64),
    Unknown,
}

impl FirmwareType {
    pub fn name(self) -> &'static str {
        match self {
            Self::X86Bios => "BIOS",
            Self::Efi32 => "UEFI (32-bit)",
            Self::Efi64 => "UEFI",
            Self::Other(_) => "other",
            Self::Unknown => "unknown",
        }
    }
}

/// Everything the kernel needs from the bootloader.
pub struct BootInfo {
    /// Offset of the higher-half direct map of physical memory.
    pub hhdm_offset: u64,
    pub memory_map: MemoryMap,
    pub framebuffer: Option<FramebufferInfo>,
    pub kernel_physical_base: u64,
    pub kernel_virtual_base: u64,
    /// Virtual address of the ACPI RSDP, if the firmware provides ACPI.
    pub rsdp: Option<u64>,
    /// Contents of the `initramfs.tar` boot module, if present.
    pub initramfs: Option<&'static [u8]>,
    /// The compressed signed Browser package carried beside the initramfs on
    /// the release's EFI system partition and loaded as a separate Limine
    /// module. It is deliberately not part of the initramfs: an existing
    /// installation without Browser stages it on persistent storage so the
    /// ordinary StoatPKG pass can upgrade it without rebuilding the boot image.
    pub browser_package: Option<&'static [u8]>,
    /// A complete installable StoatOS GPT/ESP image carried by the installer
    /// live medium. Its absence means this boot is not an installation source;
    /// the installer app reports that instead of inventing a payload. Product
    /// kernels still receive the field (it is boot metadata) but do not compile
    /// the installer app that consumes it.
    #[allow(dead_code)]
    pub install_image: Option<&'static [u8]>,
    /// The Security edition of the installable image, carried by the same live
    /// medium. The installer writes this one when the user selects the Security
    /// edition; it is absent on media built without it.
    #[allow(dead_code)]
    pub install_security_image: Option<&'static [u8]>,
    /// Copied out of the bootloader's response so that memory can be reclaimed.
    bootloader_name: FixedString<32>,
    bootloader_version: FixedString<32>,
    pub firmware: FirmwareType,
    pub boot_unix_time: Option<i64>,
    pub tsc_hz: Option<u64>,
    pub base_revision: u64,
}

static BOOT_INFO: Once<BootInfo> = Once::new();

/// Validates the bootloader handoff and records it. Call exactly once, first.
///
/// # Panics
/// Panics with a descriptive message if the bootloader did not honour a request
/// the kernel cannot run without (base revision, HHDM, memory map, kernel
/// address).
pub fn init() -> &'static BootInfo {
    assert!(
        BASE_REVISION.is_supported(),
        "bootloader does not support Limine base revision {} (loaded revision: {:?})",
        limine::SUPPORTED_BASE_REVISION,
        BASE_REVISION.loaded_revision()
    );
    let base_revision = BASE_REVISION.loaded_revision().unwrap_or(limine::SUPPORTED_BASE_REVISION);

    let hhdm = HHDM.response().expect("Limine did not provide the HHDM offset");
    let memmap = MEMMAP.response().expect("Limine did not provide a memory map");
    let exe = EXECUTABLE_ADDRESS.response().expect("Limine did not provide the kernel's load address");

    let mut map = MemoryMap {
        regions: [MemoryRegion { base: 0, length: 0, kind: RegionKind::Reserved }; MAX_MEMORY_REGIONS],
        len: 0,
        truncated: false,
    };
    for entry in memmap.entries() {
        if map.len == MAX_MEMORY_REGIONS {
            map.truncated = true;
            break;
        }
        map.regions[map.len] = MemoryRegion { base: entry.base, length: entry.length, kind: RegionKind::from_raw(entry.kind) };
        map.len += 1;
    }

    // Prefer a 32-bit-per-pixel RGB framebuffer; fall back to the first RGB one.
    let framebuffer = FRAMEBUFFER.response().and_then(|resp| {
        let usable = |f: &&limine::RawFramebuffer| f.memory_model == limine::FRAMEBUFFER_RGB;
        resp.framebuffers().find(|f| usable(f) && f.bpp == 32).or_else(|| resp.framebuffers().find(|f| usable(f)))
    });
    let framebuffer = framebuffer.map(|f| FramebufferInfo {
        address: f.address as u64,
        width: f.width as usize,
        height: f.height as usize,
        pitch: f.pitch as usize,
        bits_per_pixel: f.bpp,
        red: ChannelLayout { size: f.red_mask_size, shift: f.red_mask_shift },
        green: ChannelLayout { size: f.green_mask_size, shift: f.green_mask_shift },
        blue: ChannelLayout { size: f.blue_mask_size, shift: f.blue_mask_shift },
    });

    let initramfs = MODULES.response().and_then(|resp| resp.modules().find(|m| m.path().ends_with("initramfs.tar")).map(|m| m.data()));
    let browser_package = MODULES
        .response()
        .and_then(|resp| resp.modules().find(|m| m.path().ends_with("stoat-browser.sapp.z")).map(|m| m.data()));
    #[cfg(feature = "installer-target")]
    let install_image = MODULES.response().and_then(|resp| resp.modules().find(|m| m.path().ends_with("install.img")).map(|m| m.data()));
    #[cfg(feature = "installer-target")]
    let install_security_image =
        MODULES.response().and_then(|resp| resp.modules().find(|m| m.path().ends_with("install-security.img")).map(|m| m.data()));
    #[cfg(not(feature = "installer-target"))]
    let install_image = None;
    #[cfg(not(feature = "installer-target"))]
    let install_security_image = None;

    let firmware = match FIRMWARE_TYPE.response().map(|r| r.firmware_type) {
        Some(0) => FirmwareType::X86Bios,
        Some(1) => FirmwareType::Efi32,
        Some(2) => FirmwareType::Efi64,
        Some(other) => FirmwareType::Other(other),
        None => FirmwareType::Unknown,
    };

    if map.was_truncated() {
        crate::log::warn!("boot", "the memory map has more than {MAX_MEMORY_REGIONS} entries; the excess is ignored");
    }
    #[cfg(feature = "installer-target")]
    if let Some(image) = install_image {
        crate::log::info!("boot", "installation image module present ({} bytes)", image.len());
    }
    #[cfg(feature = "installer-target")]
    if let Some(image) = install_security_image {
        crate::log::info!("boot", "Security edition image module present ({} bytes)", image.len());
    }

    let info = BootInfo {
        hhdm_offset: hhdm.offset,
        memory_map: map,
        framebuffer,
        kernel_physical_base: exe.physical_base,
        kernel_virtual_base: exe.virtual_base,
        rsdp: RSDP.response().map(|r| r.address as u64).filter(|&a| a != 0),
        initramfs,
        browser_package,
        install_image,
        install_security_image,
        bootloader_name: fixed(BOOTLOADER_INFO.response().map_or("unknown", |r| r.name())),
        bootloader_version: fixed(BOOTLOADER_INFO.response().map_or("", |r| r.version())),
        firmware,
        boot_unix_time: DATE_AT_BOOT.response().map(|r| r.timestamp),
        tsc_hz: TSC_FREQUENCY.response().map(|r| r.frequency),
        base_revision,
    };
    let _ = BOOT_INFO.set(info);
    BOOT_INFO.expect("boot info")
}

fn fixed(text: &str) -> FixedString<32> {
    let mut out = FixedString::new();
    out.push_str(text);
    out
}

impl BootInfo {
    pub fn bootloader_name(&self) -> &str {
        self.bootloader_name.as_str()
    }

    pub fn bootloader_version(&self) -> &str {
        self.bootloader_version.as_str()
    }
}

/// The validated boot information.
pub fn info() -> &'static BootInfo {
    BOOT_INFO.expect("boot info")
}

/// The bootloader's multiprocessor table, when the MP request was honoured.
/// The bootloader parks secondary processors until the kernel writes their
/// `goto_address`; this response must be consumed before bootloader memory is
/// reclaimed.
pub fn mp() -> Option<&'static limine::MpResponse> {
    MP.response()
}

/// The executable command line. `nosmp` is honoured as a safe single-CPU
/// diagnostic boot option before any secondary processor is released.
pub fn cmdline() -> &'static str {
    CMDLINE.response().map_or("", limine::CmdlineResponse::cmdline)
}
