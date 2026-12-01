//! Bindings for the Limine boot protocol (base revision 6).
//!
//! This is StoatOS's own implementation of the documented ABI
//! (<https://github.com/limine-bootloader/limine-protocol>), written against
//! `PROTOCOL.md` of Limine v12. Only the features the kernel uses are defined.
//!
//! The protocol works by scanning the loaded kernel image for request
//! structures carrying magic IDs. The bootloader stores a response pointer into
//! each request it understands before jumping to the kernel. Requests are
//! therefore `static`s with interior mutability that the kernel only reads
//! (volatile, because the compiler cannot see the bootloader's writes).

use core::cell::UnsafeCell;
use core::ffi::{CStr, c_char};
use core::ptr;

const COMMON_MAGIC: [u64; 2] = [0xc7b1dd30df4c8b88, 0x0a82e883a194f07b];
const BASE_REVISION_MAGIC: [u64; 2] = [0xf9562b2d5c95a6c8, 0x6a7b384944536bdc];

/// Highest base revision this kernel knows how to consume.
pub const SUPPORTED_BASE_REVISION: u64 = 6;

/// Marks where the bootloader should start looking for requests.
#[repr(C)]
pub struct RequestsStartMarker([u64; 4]);

impl RequestsStartMarker {
    pub const fn new() -> Self {
        Self([0xf6b8f4b39de7d1ae, 0xfab91a6940fcb9cf, 0x785c6ed015d3e316, 0x181e920a7852b9d9])
    }
}

/// Marks where the bootloader should stop looking for requests.
#[repr(C)]
pub struct RequestsEndMarker([u64; 2]);

impl RequestsEndMarker {
    pub const fn new() -> Self {
        Self([0xadc0e0531bb10d03, 0x9572709f31764c62])
    }
}

/// The base-revision tag. The bootloader zeroes the third word if it honours
/// the requested revision.
#[repr(C)]
pub struct BaseRevision(UnsafeCell<[u64; 3]>);

// SAFETY: written only by the bootloader before the kernel starts; the kernel
// reads it with volatile loads.
unsafe impl Sync for BaseRevision {}

impl BaseRevision {
    pub const fn new(revision: u64) -> Self {
        Self(UnsafeCell::new([BASE_REVISION_MAGIC[0], BASE_REVISION_MAGIC[1], revision]))
    }

    fn word(&self, index: usize) -> u64 {
        // SAFETY: `index < 3` and the cell holds three initialised u64s.
        unsafe { ptr::read_volatile(self.0.get().cast::<u64>().add(index)) }
    }

    /// Whether the bootloader accepted the requested base revision.
    pub fn is_supported(&self) -> bool {
        self.word(2) == 0
    }

    /// The base revision the bootloader actually used, if it reports one.
    pub fn loaded_revision(&self) -> Option<u64> {
        let loaded = self.word(1);
        (loaded != BASE_REVISION_MAGIC[1]).then_some(loaded)
    }
}

/// A request: magic ID, revision, a response slot the bootloader fills in, and
/// optional request-specific data `E`.
#[repr(C)]
pub struct Request<R, E = ()> {
    id: [u64; 4],
    revision: u64,
    response: UnsafeCell<*const R>,
    extra: E,
}

// SAFETY: the response slot is written once by the bootloader before the
// kernel runs; afterwards it is only read.
unsafe impl<R, E: Sync> Sync for Request<R, E> {}

impl<R, E> Request<R, E> {
    const fn with(id: [u64; 2], revision: u64, extra: E) -> Self {
        Self { id: [COMMON_MAGIC[0], COMMON_MAGIC[1], id[0], id[1]], revision, response: UnsafeCell::new(ptr::null()), extra }
    }

    /// The bootloader's response, or `None` if the request was not honoured.
    ///
    /// Responses live in bootloader-reclaimable memory which StoatOS never
    /// reclaims, so the `'static` lifetime is accurate.
    pub fn response(&self) -> Option<&'static R> {
        // SAFETY: the slot is a valid, aligned pointer-sized cell; the pointer
        // it holds is either null or points at a response the bootloader built.
        unsafe { ptr::read_volatile(self.response.get()).as_ref() }
    }
}

/* ---------------------------------------------------------------- features */

#[repr(C)]
pub struct HhdmResponse {
    pub revision: u64,
    /// Virtual address at which all of physical memory is directly mapped.
    pub offset: u64,
}

pub type HhdmRequest = Request<HhdmResponse>;

impl HhdmRequest {
    pub const fn new() -> Self {
        Self::with([0x48dcf1cb8ad2b852, 0x63984e959a98244b], 0, ())
    }
}

/// Memory-map entry types.
pub mod memmap_type {
    pub const USABLE: u64 = 0;
    pub const RESERVED: u64 = 1;
    pub const ACPI_RECLAIMABLE: u64 = 2;
    pub const ACPI_NVS: u64 = 3;
    pub const BAD_MEMORY: u64 = 4;
    pub const BOOTLOADER_RECLAIMABLE: u64 = 5;
    pub const EXECUTABLE_AND_MODULES: u64 = 6;
    pub const FRAMEBUFFER: u64 = 7;
    pub const RESERVED_MAPPED: u64 = 8;
}

#[repr(C)]
pub struct MemmapEntry {
    pub base: u64,
    pub length: u64,
    pub kind: u64,
}

#[repr(C)]
pub struct MemmapResponse {
    pub revision: u64,
    entry_count: u64,
    entries: *const *const MemmapEntry,
}

impl MemmapResponse {
    /// Iterates the memory map entries (sorted by base address).
    pub fn entries(&self) -> impl Iterator<Item = &'static MemmapEntry> + '_ {
        let count = self.entry_count as usize;
        // SAFETY: the bootloader guarantees `entries` points at `entry_count`
        // non-null pointers to valid entries, all in reclaimable memory.
        let list = unsafe { core::slice::from_raw_parts(self.entries, count) };
        // SAFETY: each pointer is non-null and points to a valid entry.
        list.iter().map(|&e| unsafe { &*e })
    }
}

pub type MemmapRequest = Request<MemmapResponse>;

impl MemmapRequest {
    pub const fn new() -> Self {
        Self::with([0x67cf3d9d378a806f, 0xe304acdfc50c3c62], 0, ())
    }
}

/// `memory_model` value for direct-colour RGB framebuffers.
pub const FRAMEBUFFER_RGB: u8 = 1;

/// Framebuffer description (response revision 0 layout; later fields exist but
/// the kernel does not use them).
#[repr(C)]
pub struct RawFramebuffer {
    pub address: *mut u8,
    pub width: u64,
    pub height: u64,
    pub pitch: u64,
    pub bpp: u16,
    pub memory_model: u8,
    pub red_mask_size: u8,
    pub red_mask_shift: u8,
    pub green_mask_size: u8,
    pub green_mask_shift: u8,
    pub blue_mask_size: u8,
    pub blue_mask_shift: u8,
    _unused: [u8; 7],
    pub edid_size: u64,
    pub edid: *const u8,
}

#[repr(C)]
pub struct FramebufferResponse {
    pub revision: u64,
    framebuffer_count: u64,
    framebuffers: *const *const RawFramebuffer,
}

impl FramebufferResponse {
    /// Iterates the available framebuffers.
    pub fn framebuffers(&self) -> impl Iterator<Item = &'static RawFramebuffer> + '_ {
        let count = self.framebuffer_count as usize;
        // SAFETY: see `MemmapResponse::entries`.
        let list = unsafe { core::slice::from_raw_parts(self.framebuffers, count) };
        // SAFETY: each pointer is non-null and points to a valid framebuffer.
        list.iter().map(|&f| unsafe { &*f })
    }
}

pub type FramebufferRequest = Request<FramebufferResponse>;

impl FramebufferRequest {
    pub const fn new() -> Self {
        Self::with([0x9d5827dcd881dd75, 0xa3148604f6fab11b], 0, ())
    }
}

#[repr(C)]
pub struct ExecutableAddressResponse {
    pub revision: u64,
    pub physical_base: u64,
    pub virtual_base: u64,
}

pub type ExecutableAddressRequest = Request<ExecutableAddressResponse>;

impl ExecutableAddressRequest {
    pub const fn new() -> Self {
        Self::with([0x71ba76863cc55f63, 0xb2644a48c516a487], 0, ())
    }
}

#[repr(C)]
pub struct RsdpResponse {
    pub revision: u64,
    /// Virtual (HHDM) address of the ACPI RSDP for base revisions other than 3.
    pub address: *const u8,
}

pub type RsdpRequest = Request<RsdpResponse>;

impl RsdpRequest {
    pub const fn new() -> Self {
        Self::with([0xc5e77b6b397e7b43, 0x27637845accdcf3c], 0, ())
    }
}

/* ------------------------------------------------------------- multiprocessor */

/// One processor in the bootloader's MP response. `goto_address` is written by
/// the kernel to release a parked AP; the bootloader passes this structure to
/// the AP entry point in RDI.
#[repr(C)]
pub struct MpInfo {
    pub processor_id: u32,
    pub lapic_id: u32,
    reserved: u64,
    /// Written atomically by the kernel; the type is an integer because the
    /// bootloader owns this memory and the value is a code address.
    pub goto_address: core::sync::atomic::AtomicU64,
    pub extra_argument: u64,
}

#[repr(C)]
pub struct MpResponse {
    pub revision: u64,
    pub flags: u32,
    pub bsp_lapic_id: u32,
    cpu_count: u64,
    cpus: *const *const MpInfo,
}

impl MpResponse {
    /// The processors reported by the bootloader. The list includes the BSP.
    pub fn cpus(&self) -> &'static [*const MpInfo] {
        let count = self.cpu_count as usize;
        // SAFETY: the bootloader guarantees `cpu_count` non-null pointers to
        // valid `limine_mp_info` records in its reclaimable memory.
        unsafe { core::slice::from_raw_parts(self.cpus, count) }
    }
}

pub type MpRequest = Request<MpResponse, u64>;

impl MpRequest {
    pub const fn new() -> Self {
        Self::with([0x95a67b819a1b857e, 0xa0b61b723b6a73e0], 0, 0)
    }
}

/* ---------------------------------------------------------- executable cmdline */

#[repr(C)]
pub struct CmdlineResponse {
    pub revision: u64,
    cmdline: *const c_char,
}

impl CmdlineResponse {
    /// The command line supplied by the bootloader, or an empty string.
    pub fn cmdline(&self) -> &'static str {
        // SAFETY: Limine owns a NUL-terminated string for the life of the boot.
        if self.cmdline.is_null() { "" } else { cstr(self.cmdline) }
    }
}

pub type CmdlineRequest = Request<CmdlineResponse>;

impl CmdlineRequest {
    pub const fn new() -> Self {
        Self::with([0x4b161536e598651e, 0xb390ad4a2f1f303a], 0, ())
    }
}

#[repr(C)]
pub struct BootloaderInfoResponse {
    pub revision: u64,
    name: *const c_char,
    version: *const c_char,
}

impl BootloaderInfoResponse {
    pub fn name(&self) -> &'static str {
        cstr(self.name)
    }

    pub fn version(&self) -> &'static str {
        cstr(self.version)
    }
}

pub type BootloaderInfoRequest = Request<BootloaderInfoResponse>;

impl BootloaderInfoRequest {
    pub const fn new() -> Self {
        Self::with([0xf55038d8e2a1202f, 0x279426fcf5f59740], 0, ())
    }
}

#[repr(C)]
pub struct FirmwareTypeResponse {
    pub revision: u64,
    pub firmware_type: u64,
}

pub type FirmwareTypeRequest = Request<FirmwareTypeResponse>;

impl FirmwareTypeRequest {
    pub const fn new() -> Self {
        Self::with([0x8c2f75d90bef28a8, 0x7045a4688eac00c3], 0, ())
    }
}

#[repr(C)]
pub struct DateAtBootResponse {
    pub revision: u64,
    pub timestamp: i64,
}

pub type DateAtBootRequest = Request<DateAtBootResponse>;

impl DateAtBootRequest {
    pub const fn new() -> Self {
        Self::with([0x502746e184c088aa, 0xfbc5ec83e6327893], 0, ())
    }
}

#[repr(C)]
pub struct TscFrequencyResponse {
    pub revision: u64,
    pub frequency: u64,
}

pub type TscFrequencyRequest = Request<TscFrequencyResponse>;

impl TscFrequencyRequest {
    pub const fn new() -> Self {
        Self::with([0x10f2ee1d87d195e4, 0xf747a2b78f6ddb31], 0, ())
    }
}

/// A file (module) loaded by the bootloader.
#[repr(C)]
pub struct File {
    pub revision: u64,
    address: *const u8,
    size: u64,
    path: *const c_char,
    string: *const c_char,
    pub media_type: u32,
    _unused: u32,
    pub tftp_ipv4: [u8; 4],
    pub tftp_port: u32,
    pub partition_index: u32,
    pub mbr_disk_id: u32,
    pub gpt_disk_uuid: [u8; 16],
    pub gpt_part_uuid: [u8; 16],
    pub part_uuid: [u8; 16],
}

impl File {
    /// The file's contents (loaded into memory by the bootloader).
    pub fn data(&self) -> &'static [u8] {
        // SAFETY: the bootloader maps `size` bytes at `address` and keeps them
        // alive in "executable and modules" memory that is never reclaimed.
        unsafe { core::slice::from_raw_parts(self.address, self.size as usize) }
    }

    /// Path of the file within its volume, with a leading slash.
    pub fn path(&self) -> &'static str {
        cstr(self.path)
    }
}

#[repr(C)]
pub struct ModuleResponse {
    pub revision: u64,
    module_count: u64,
    modules: *const *const File,
}

impl ModuleResponse {
    /// Iterates the loaded modules in configuration order.
    pub fn modules(&self) -> impl Iterator<Item = &'static File> + '_ {
        let count = self.module_count as usize;
        // SAFETY: see `MemmapResponse::entries`.
        let list = unsafe { core::slice::from_raw_parts(self.modules, count) };
        // SAFETY: each pointer is non-null and points to a valid file record.
        list.iter().map(|&f| unsafe { &*f })
    }
}

/// Module request: no internal modules, everything comes from the config file.
pub type ModuleRequest = Request<ModuleResponse, ModuleRequestData>;

#[repr(C)]
pub struct ModuleRequestData {
    internal_module_count: u64,
    internal_modules: *const *const (),
}

// SAFETY: contains only a null pointer constant.
unsafe impl Sync for ModuleRequestData {}

impl ModuleRequest {
    pub const fn new() -> Self {
        Self::with(
            [0x3e7e279702be32af, 0xca1c4f3bd1280cee],
            1,
            ModuleRequestData { internal_module_count: 0, internal_modules: ptr::null() },
        )
    }
}

/// Converts a bootloader-provided C string to `&str`.
fn cstr(p: *const c_char) -> &'static str {
    if p.is_null() {
        return "";
    }
    // SAFETY: the protocol guarantees NUL-terminated strings in reclaimable memory.
    unsafe { CStr::from_ptr(p) }.to_str().unwrap_or("<non-utf8>")
}
