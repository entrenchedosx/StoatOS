//! Bounded ELF64 executable validation for StoatOS ABI v1.
//!
//! This crate never trusts native structure casts or offsets from the file.
//! It validates the complete image before the kernel allocates process pages.
//!
//! Two image roles are accepted (Phase 25):
//!
//! * `ET_EXEC` images linked at absolute addresses, as before; and
//! * `ET_DYN` (PIE) images whose segments and entry are offsets from a load
//!   bias the kernel chooses.
//!
//! A PIE image without `PT_INTERP` is a *static* PIE: the only dynamic
//! relocations it may carry are `R_X86_64_RELATIVE`, which the kernel applies
//! before entry. Any other relocation type needs an interpreter, which is what
//! the `PT_INTERP` path is for. `PT_INTERP` names one absolute path, and the
//! path must be one of the system interpreters: the kernel never launches an
//! image as an interpreter merely because an executable asked for it.
#![no_std]

extern crate alloc;
use alloc::vec::Vec;

pub const USER_IMAGE_START: u64 = 0x0040_0000;
pub const USER_IMAGE_END: u64 = 0x4000_0000;
/// The interpreter is a separate, statically linked image. It is linked above
/// the application image window so a main image can never overlap it.
pub const INTERP_IMAGE_START: u64 = 0x4000_0000;
pub const INTERP_IMAGE_END: u64 = 0x4800_0000;
pub const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_TLS_BYTES: u64 = 1024 * 1024;
/// Bounds of a `PT_GNU_STACK` size request. The upper limit keeps the main
/// stack clear of the thread-stack slots below `0x7ff00000`.
pub const MIN_STACK_BYTES: u64 = 16 * 1024;
pub const MAX_STACK_BYTES: u64 = 512 * 1024;
/// Longest `PT_INTERP` path accepted, including its terminator.
pub const MAX_INTERP_PATH: usize = 128;
/// The only interpreter the kernel will launch. It is a system file: the VFS
/// write policy allows user processes to modify only `/home` and `/tmp`, so an
/// unprivileged program cannot replace it.
pub const SYSTEM_INTERP: &[u8] = b"/lib/ld-stoatos.so";
const LEGACY_SYSTEM_INTERP: &[u8] = b"/lib/ld-tigeros.so";
/// Bounded relative-relocation table: 24 bytes each, at most 2 MiB.
const MAX_RELA_BYTES: u64 = 2 * 1024 * 1024;
const PAGE: u64 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Header,
    Unsupported,
    Truncated,
    Address,
    Permissions,
    Overlap,
    TooLarge,
    Entry,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Linked at absolute virtual addresses; the load bias is zero.
    Executable,
    /// Position independent: every address is an offset from a chosen bias.
    Pie,
}

#[derive(Clone, Copy, Debug)]
pub struct Segment<'a> {
    pub vaddr: u64,
    pub memory_size: u64,
    pub flags: u32,
    pub data: &'a [u8],
}

impl Segment<'_> {
    pub fn writable(&self) -> bool {
        self.flags & 2 != 0
    }
    pub fn executable(&self) -> bool {
        self.flags & 1 != 0
    }
    pub fn readable(&self) -> bool {
        self.flags & 4 != 0
    }
    pub fn pages(&self) -> u64 {
        self.memory_size.div_ceil(PAGE)
    }
}

#[derive(Debug)]
pub struct Executable<'a> {
    pub kind: Kind,
    /// The entry point: absolute for `Kind::Executable`, an offset from the
    /// load bias for `Kind::Pie`.
    pub entry: u64,
    pub segments: Vec<Segment<'a>>,
    /// Initial-exec TLS template (`PT_TLS`), if the image has one.
    pub tls: Option<TlsSegment<'a>>,
    /// Main-stack size requested by `PT_GNU_STACK` (`-z stack-size=`), rounded up
    /// to whole pages. `None` selects the kernel default.
    pub stack_bytes: Option<u64>,
    /// Requested interpreter, without its terminator. Always one of the
    /// `SYSTEM_INTERP` paths.
    pub interp: Option<&'a [u8]>,
    /// `(destination, addend)` pairs for the `R_X86_64_RELATIVE` entries of a
    /// PIE image without an interpreter. Both are offsets from the load bias:
    /// the kernel writes `bias + addend` at `bias + destination`. A RELA entry
    /// carries its addend explicitly; the destination word in the file is not
    /// an addend and is normally zero.
    pub relative: Vec<(u64, u64)>,
    /// `PT_GNU_RELRO`: `(page-aligned start, page count)` relative to the
    /// image base. The kernel makes this range read-only after applying the
    /// load bias, so late writes to the GOT or `.data.rel.ro` fault. A dynamic
    /// executable leaves it to its interpreter, which must apply relocations
    /// first and protect the range after binding.
    pub relro: Option<(u64, u64)>,
    /// Address of the program header table relative to the image base, for the
    /// initial `AT_PHDR`.
    pub phdr: u64,
    pub phnum: u16,
    /// End of the highest segment, relative to the image base. Bounds the load
    /// bias the kernel may choose.
    pub image_end: u64,
}

/// A static TLS image. The kernel copies this template for every thread and
/// points that thread's FS base immediately after the aligned image (the
/// x86-64 variant-II layout used by `R_X86_64_TPOFF64`).
#[derive(Clone, Copy, Debug)]
pub struct TlsSegment<'a> {
    pub vaddr: u64,
    pub memory_size: u64,
    pub align: u64,
    pub data: &'a [u8],
}

fn bytes(data: &[u8], offset: usize, count: usize) -> Result<&[u8], Error> {
    data.get(offset..offset.checked_add(count).ok_or(Error::Truncated)?).ok_or(Error::Truncated)
}
fn u16_at(data: &[u8], offset: usize) -> Result<u16, Error> {
    Ok(u16::from_le_bytes(bytes(data, offset, 2)?.try_into().unwrap()))
}
fn u32_at(data: &[u8], offset: usize) -> Result<u32, Error> {
    Ok(u32::from_le_bytes(bytes(data, offset, 4)?.try_into().unwrap()))
}
fn u64_at(data: &[u8], offset: usize) -> Result<u64, Error> {
    Ok(u64::from_le_bytes(bytes(data, offset, 8)?.try_into().unwrap()))
}

/// Validate an x86-64 image that the kernel will execute himself.
pub fn parse(data: &[u8]) -> Result<Executable<'_>, Error> {
    parse_with(data, (USER_IMAGE_START, USER_IMAGE_END), true)
}

/// Validate the system interpreter image: it is statically linked, has no
/// interpreter of its own, and lives in the interpreter window.
pub fn parse_interpreter(data: &[u8]) -> Result<Executable<'_>, Error> {
    let image = parse_with(data, (INTERP_IMAGE_START, INTERP_IMAGE_END), false)?;
    if image.kind != Kind::Executable {
        // The bootstrap sequence of an ET_DYN interpreter would have to apply
        // its own relocations before it can use its own C library. The shipped
        // interpreter is a non-PIE static ET_EXEC at a fixed address, so a PIE
        // interpreter is refused rather than half-supported.
        return Err(Error::Unsupported);
    }
    Ok(image)
}

/// True when the `PT_INTERP` path is structurally safe: absolute, bounded,
/// printable, no empty, `.` or `..` components. The content policy (which
/// interpreter is trusted) is checked separately against [`SYSTEM_INTERP`].
pub fn interp_path_is_safe(path: &[u8]) -> bool {
    if path.len() < 2 || path.len() >= MAX_INTERP_PATH || path[0] != b'/' {
        return false;
    }
    if path.iter().any(|&b| b < 0x21 || b == 0x7f || b == b'\\') {
        return false;
    }
    let mut start = 0;
    while start < path.len() {
        if path[start] != b'/' {
            return false;
        }
        let rest = &path[start + 1..];
        let end = rest.iter().position(|&b| b == b'/').unwrap_or(rest.len());
        let component = &rest[..end];
        if component.is_empty() || component == b"." || component == b".." {
            return false;
        }
        start += 1 + end;
    }
    true
}

fn parse_with(data: &[u8], window: (u64, u64), allow_interp: bool) -> Result<Executable<'_>, Error> {
    let header = bytes(data, 0, 64)?;
    if &header[..7] != b"\x7fELF\x02\x01\x01" || header[7] != 0 || u16_at(data, 52)? != 64 {
        return Err(Error::Header);
    }
    let kind = match u16_at(data, 16)? {
        2 => Kind::Executable,
        3 => Kind::Pie,
        _ => return Err(Error::Unsupported),
    };
    if u16_at(data, 18)? != 62 || u32_at(data, 20)? != 1 || u16_at(data, 54)? != 56 {
        return Err(Error::Unsupported);
    }
    let phnum = u16_at(data, 56)?;
    let count = usize::from(phnum);
    if count == 0 || count > 32 {
        return Err(Error::TooLarge);
    }
    let table = usize::try_from(u64_at(data, 32)?).map_err(|_| Error::Truncated)?;
    bytes(data, table, count * 56)?;
    let span = window.1.checked_sub(window.0).ok_or(Error::Address)?;
    let mut segments: Vec<Segment<'_>> = Vec::new();
    let mut tls = None;
    let mut stack_bytes = None;
    let mut interp = None;
    let mut dynamic = None;
    let mut relro_request = None;
    let mut phdr_vaddr = None;
    let mut first_load = None;
    let mut total = 0u64;
    let mut image_end = 0u64;
    for i in 0..count {
        let ph = table + i * 56;
        let kind_code = u32_at(data, ph)?;
        if kind_code == 3 {
            if !allow_interp {
                return Err(Error::Unsupported);
            }
            if interp.is_some() {
                return Err(Error::Unsupported);
            }
            let offset = usize::try_from(u64_at(data, ph + 8)?).map_err(|_| Error::Truncated)?;
            let filesz = u64_at(data, ph + 32)?;
            let size = usize::try_from(filesz).map_err(|_| Error::Truncated)?;
            let path = bytes(data, offset, size)?;
            // The path includes its NUL terminator and nothing after it.
            if path.last() != Some(&0) || path[..path.len().saturating_sub(1)].contains(&0) {
                return Err(Error::Unsupported);
            }
            let path = &path[..path.len() - 1];
            if !interp_path_is_safe(path) || !matches!(path, SYSTEM_INTERP | LEGACY_SYSTEM_INTERP) {
                return Err(Error::Unsupported);
            }
            interp = Some(path);
            continue;
        }
        if kind_code == 0x6474_e551 {
            if u32_at(data, ph + 4)? & 1 != 0 {
                return Err(Error::Permissions);
            }
            // A zero size means "no preference". Anything else must fit the
            // window the kernel reserves for the main stack.
            let requested = u64_at(data, ph + 40)?;
            if requested != 0 {
                if !(MIN_STACK_BYTES..=MAX_STACK_BYTES).contains(&requested) {
                    return Err(Error::TooLarge);
                }
                stack_bytes = Some(requested.div_ceil(PAGE) * PAGE);
            }
            continue;
        }
        if kind_code == 7 {
            if tls.is_some() {
                return Err(Error::Unsupported);
            }
            let offset = usize::try_from(u64_at(data, ph + 8)?).map_err(|_| Error::Truncated)?;
            let vaddr = u64_at(data, ph + 16)?;
            let filesz = u64_at(data, ph + 32)?;
            let memsz = u64_at(data, ph + 40)?;
            let align = u64_at(data, ph + 48)?;
            if filesz > memsz || memsz > MAX_TLS_BYTES {
                return Err(Error::TooLarge);
            }
            if align != 0 && (!align.is_power_of_two() || align > PAGE) {
                return Err(Error::Address);
            }
            let size = usize::try_from(filesz).map_err(|_| Error::Truncated)?;
            tls = Some(TlsSegment { vaddr, memory_size: memsz, align: align.max(1), data: bytes(data, offset, size)? });
            continue;
        }
        if kind_code == 0x6474_e552 {
            if relro_request.is_some() {
                return Err(Error::Unsupported);
            }
            let vaddr = u64_at(data, ph + 16)?;
            let size = u64_at(data, ph + 40)?;
            if size != 0 {
                relro_request = Some((vaddr, size));
            }
            continue;
        }
        if kind_code == 6 {
            // PT_PHDR is the most reliable way to locate the header table
            // after a load bias has been applied.
            phdr_vaddr = Some(u64_at(data, ph + 16)?);
            continue;
        }
        if kind_code == 2 {
            dynamic = Some((u64_at(data, ph + 16)?, u64_at(data, ph + 40)?));
            continue;
        }
        if kind_code != 1 {
            continue;
        }
        let flags = u32_at(data, ph + 4)?;
        let offset = u64_at(data, ph + 8)?;
        let vaddr = u64_at(data, ph + 16)?;
        let filesz = u64_at(data, ph + 32)?;
        let memsz = u64_at(data, ph + 40)?;
        let align = u64_at(data, ph + 48)?;
        if filesz > memsz {
            return Err(Error::Truncated);
        }
        if memsz == 0 {
            continue;
        }
        if flags & !7 != 0 || flags & 4 == 0 || flags & 3 == 3 {
            return Err(Error::Permissions);
        }
        let end = vaddr.checked_add(memsz).ok_or(Error::Address)?;
        // A PIE segment address is relative to the load bias; an absolute
        // image must already lie inside the window.
        let (start_bound, end_bound) = match kind {
            Kind::Executable => (window.0, window.1),
            Kind::Pie => (0, span),
        };
        if vaddr < start_bound
            || end > end_bound
            || !vaddr.is_multiple_of(PAGE)
            || !offset.is_multiple_of(PAGE)
            || align != 0 && (!align.is_power_of_two() || vaddr % align != offset % align)
        {
            return Err(Error::Address);
        }
        let rounded = memsz.checked_add(PAGE - 1).ok_or(Error::TooLarge)? / PAGE * PAGE;
        total = total.checked_add(rounded).ok_or(Error::TooLarge)?;
        if total > MAX_IMAGE_BYTES {
            return Err(Error::TooLarge);
        }
        for other in &segments {
            let other_end = other.vaddr + other.memory_size.div_ceil(PAGE) * PAGE;
            if vaddr < other_end && other.vaddr < vaddr + rounded {
                return Err(Error::Overlap);
            }
        }
        let start = usize::try_from(offset).map_err(|_| Error::Truncated)?;
        let size = usize::try_from(filesz).map_err(|_| Error::Truncated)?;
        let contents = bytes(data, start, size)?;
        image_end = image_end.max(vaddr + rounded);
        first_load.get_or_insert((vaddr, offset));
        segments.push(Segment { vaddr, memory_size: memsz, flags, data: contents });
    }
    let entry = u64_at(data, 24)?;
    if !segments.iter().any(|s| s.executable() && entry >= s.vaddr && entry < s.vaddr + s.memory_size) {
        return Err(Error::Entry);
    }
    // `PT_PHDR` is preferred. Otherwise the header table is at file offset
    // `e_phoff`, which the first LOAD maps at `vaddr - offset + e_phoff`.
    let (first_vaddr, first_offset) = first_load.ok_or(Error::Entry)?;
    let phdr = match phdr_vaddr {
        Some(vaddr) => vaddr,
        None => first_vaddr.checked_sub(first_offset).and_then(|base| base.checked_add(u64_at(data, 32).ok()?)).ok_or(Error::Address)?,
    };
    // The kernel hands this address to userspace as AT_PHDR, so it is only
    // usable when a LOAD segment maps it. The Rust userspace linker places the
    // header table below the first segment (offset 0x40, first LOAD at 0x1000);
    // those images load normally, but report no AT_PHDR rather than an address
    // a program would fault on if it dereferenced it.
    let phdr = if segments.iter().any(|s| s.readable() && phdr >= s.vaddr && phdr < s.vaddr + s.memory_size) { phdr } else { 0 };
    // An ET_DYN image without a dynamic section is not a PIE: there is no
    // relocation table that could make its code position independent, so
    // loading it at a chosen bias would execute the wrong addresses. Such a
    // file proves nothing by being ET_DYN and must be refused (a real PIE, and
    // every shared object, always has PT_DYNAMIC).
    if kind == Kind::Pie && dynamic.is_none() {
        return Err(Error::Unsupported);
    }
    let relro = match relro_request {
        Some((vaddr, size)) => {
            // The range is a request to restrict memory this image already
            // owns. It must lie inside one writable LOAD segment: a range that
            // reaches outside cannot be mapped or protected by the loader, and
            // accepting it would make the kernel act on a malformed image.
            let end = vaddr.checked_add(size).ok_or(Error::Address)?;
            let start = vaddr & !(PAGE - 1);
            let end_page = end.checked_add(PAGE - 1).ok_or(Error::TooLarge)? / PAGE * PAGE;
            let covered = segments.iter().any(|segment| {
                segment.writable() && start >= segment.vaddr && end_page <= segment.vaddr + segment.memory_size.div_ceil(PAGE) * PAGE
            });
            if end_page <= start || !covered {
                return Err(Error::Address);
            }
            Some((start, (end_page - start) / PAGE))
        }
        None => None,
    };
    let relative = match (kind, interp) {
        (Kind::Pie, None) => match dynamic {
            Some((vaddr, size)) => relative_relocations((vaddr, size), &segments)?,
            None => Vec::new(),
        },
        _ => Vec::new(),
    };
    Ok(Executable { kind, entry, segments, tls, stack_bytes, interp, relro, relative, phdr, phnum, image_end })
}

/// Returns the file bytes backing `vaddr..vaddr + len` in a readable LOAD
/// segment. A virtual address is not a file offset: the bytes start at the
/// segment's own file offset, which `data` already encodes. A range that runs
/// into BSS has no file bytes and is refused.
fn file_backed<'a>(segments: &[Segment<'a>], vaddr: u64, len: u64) -> Result<&'a [u8], Error> {
    let segment = segments
        .iter()
        .find(|s| {
            s.readable()
                && vaddr >= s.vaddr
                && s.vaddr.checked_add(s.memory_size).is_some_and(|end| vaddr.checked_add(len).is_some_and(|range_end| range_end <= end))
        })
        .ok_or(Error::Address)?;
    let at = usize::try_from(vaddr - segment.vaddr).map_err(|_| Error::Truncated)?;
    let size = usize::try_from(len).map_err(|_| Error::Truncated)?;
    segment.data.get(at..at.checked_add(size).ok_or(Error::Truncated)?).ok_or(Error::Address)
}

/// Collects the `R_X86_64_RELATIVE` entries of a static PIE's `PT_DYNAMIC`.
/// Every destination must be an 8-byte-aligned address inside a writable LOAD
/// segment, every entry must be `RELATIVE` with symbol index zero, and any
/// other relocation form is refused by name: a static PIE never needs them.
fn relative_relocations(dynamic: (u64, u64), segments: &[Segment<'_>]) -> Result<Vec<(u64, u64)>, Error> {
    const DT_NULL: u64 = 0;
    const DT_PLTRELSZ: u64 = 2;
    const DT_RELA: u64 = 7;
    const DT_RELASZ: u64 = 8;
    const DT_RELAENT: u64 = 9;
    const DT_REL: u64 = 17;
    const DT_TEXTREL: u64 = 22;
    const DT_JMPREL: u64 = 23;
    const DT_RELR: u64 = 36;
    if dynamic.1 == 0 || !dynamic.1.is_multiple_of(16) || dynamic.1 > 4096 {
        return Err(Error::Unsupported);
    }
    let dynamic_bytes = file_backed(segments, dynamic.0, dynamic.1)?;
    let mut rela = None;
    let mut relasz = 0u64;
    let mut count = 0usize;
    for i in 0..(dynamic.1 / 16) as usize {
        let at = i * 16;
        let tag = u64_at(dynamic_bytes, at)?;
        let value = u64_at(dynamic_bytes, at + 8)?;
        if tag == DT_NULL {
            break;
        }
        count += 1;
        match tag {
            DT_RELA => rela = Some(value),
            DT_RELASZ => relasz = value,
            DT_RELAENT if value != 24 => return Err(Error::Unsupported),
            DT_REL | DT_RELR => return Err(Error::Unsupported),
            DT_TEXTREL => return Err(Error::Permissions),
            DT_JMPREL => return Err(Error::Unsupported),
            DT_PLTRELSZ if value != 0 => return Err(Error::Unsupported),
            _ => {}
        }
    }
    if count == 0 {
        return Err(Error::Unsupported);
    }
    let rela_address = match rela {
        Some(address) if relasz != 0 => address,
        _ => {
            if relasz != 0 {
                return Err(Error::Unsupported);
            }
            return Ok(Vec::new());
        }
    };
    if !relasz.is_multiple_of(24) || relasz > MAX_RELA_BYTES {
        return Err(Error::TooLarge);
    }
    let rela_bytes = file_backed(segments, rela_address, relasz)?;
    let mut entries = Vec::with_capacity((relasz / 24) as usize);
    for i in 0..(relasz / 24) as usize {
        let at = i * 24;
        let offset = u64_at(rela_bytes, at)?;
        let info = u64_at(rela_bytes, at + 8)?;
        let kind = info as u32;
        let symbol = info >> 32;
        if kind != 8 || symbol != 0 {
            return Err(Error::Unsupported);
        }
        if offset % 8 != 0 {
            return Err(Error::Address);
        }
        let writable = segments
            .iter()
            .any(|s| s.writable() && offset >= s.vaddr && offset.checked_add(8).is_some_and(|end| end <= s.vaddr + s.memory_size));
        if !writable {
            return Err(Error::Address);
        }
        // `Elf64_Rela` is offset(8), info(8), addend(8). For RELATIVE the
        // addend is the value added to the load bias; the bytes at the
        // destination are not consulted.
        let addend = u64_at(rela_bytes, at + 16)?;
        entries.push((offset, addend));
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn image() -> Vec<u8> {
        let mut b = vec![0u8; 8192];
        b[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        b[16..18].copy_from_slice(&2u16.to_le_bytes());
        b[18..20].copy_from_slice(&62u16.to_le_bytes());
        b[20..24].copy_from_slice(&1u32.to_le_bytes());
        b[24..32].copy_from_slice(&USER_IMAGE_START.to_le_bytes());
        b[32..40].copy_from_slice(&64u64.to_le_bytes());
        b[52..54].copy_from_slice(&64u16.to_le_bytes());
        b[54..56].copy_from_slice(&56u16.to_le_bytes());
        b[56..58].copy_from_slice(&1u16.to_le_bytes());
        b[64..68].copy_from_slice(&1u32.to_le_bytes());
        b[68..72].copy_from_slice(&5u32.to_le_bytes());
        // Offset 0: the ELF header and program header table are mapped at the
        // start of the image, exactly as lld lays out a linked executable.
        b[72..80].copy_from_slice(&0u64.to_le_bytes());
        b[80..88].copy_from_slice(&USER_IMAGE_START.to_le_bytes());
        b[96..104].copy_from_slice(&4096u64.to_le_bytes());
        b[104..112].copy_from_slice(&4096u64.to_le_bytes());
        b[112..120].copy_from_slice(&4096u64.to_le_bytes());
        b[0x800] = 0xc3;
        b
    }

    /// The same layout as [`image`], but as a PIE: type 3, relative addresses,
    /// a writable data LOAD and a minimal `PT_DYNAMIC`. A real PIE always has a
    /// dynamic section, and the parser refuses an `ET_DYN` image without one.
    fn pie_image() -> Vec<u8> {
        let mut b = image();
        b[16..18].copy_from_slice(&3u16.to_le_bytes());
        b[24..32].copy_from_slice(&0x800u64.to_le_bytes());
        b[80..88].copy_from_slice(&0u64.to_le_bytes());
        b[56..58].copy_from_slice(&3u16.to_le_bytes());
        // Program header 1: writable data LOAD at image offset 0x1000.
        let data = 120;
        b[data..data + 4].copy_from_slice(&1u32.to_le_bytes());
        b[data + 4..data + 8].copy_from_slice(&6u32.to_le_bytes());
        b[data + 8..data + 16].copy_from_slice(&0x1000u64.to_le_bytes());
        b[data + 16..data + 24].copy_from_slice(&0x1000u64.to_le_bytes());
        // The dynamic table below lives in this segment's file image, not in
        // BSS, so the whole page is file-backed.
        b[data + 32..data + 40].copy_from_slice(&4096u64.to_le_bytes());
        b[data + 40..data + 48].copy_from_slice(&0x1000u64.to_le_bytes());
        b[data + 48..data + 56].copy_from_slice(&4096u64.to_le_bytes());
        // Program header 2: PT_DYNAMIC over that data segment, holding one
        // non-null tag (DT_RELASZ = 0) so the table is well formed.
        let dynamic = 176;
        b[dynamic..dynamic + 4].copy_from_slice(&2u32.to_le_bytes());
        b[dynamic + 8..dynamic + 16].copy_from_slice(&0x1000u64.to_le_bytes());
        b[dynamic + 16..dynamic + 24].copy_from_slice(&0x1000u64.to_le_bytes());
        b[dynamic + 32..dynamic + 40].copy_from_slice(&16u64.to_le_bytes());
        b[dynamic + 40..dynamic + 48].copy_from_slice(&16u64.to_le_bytes());
        b[0x1000..0x1008].copy_from_slice(&8u64.to_le_bytes()); // DT_RELASZ
        b[0x1008..0x1010].copy_from_slice(&0u64.to_le_bytes());
        b
    }

    #[test]
    fn valid_load_and_bss() {
        let b = image();
        let e = parse(&b).unwrap();
        assert_eq!(e.kind, Kind::Executable);
        assert_eq!(e.entry, USER_IMAGE_START);
        assert_eq!(e.segments[0].data.len(), 4096);
        assert_eq!(e.segments[0].data[0x800], 0xc3);
        assert_eq!(e.segments[0].memory_size, 4096);
        assert!(!e.segments[0].writable());
        assert_eq!(e.phdr, USER_IMAGE_START + 64);
        assert_eq!(e.phnum, 1);
    }

    #[test]
    fn a_pie_is_relative_and_bounded() {
        let b = pie_image();
        let e = parse(&b).unwrap();
        assert_eq!(e.kind, Kind::Pie);
        assert_eq!(e.entry, 0x800);
        assert_eq!(e.segments[0].vaddr, 0);
        assert_eq!(e.image_end, 0x2000);
        assert_eq!(e.phdr, 64);
        // The type byte alone is not a PIE: without PT_DYNAMIC there is no
        // relocation table, so the image cannot be loaded at a bias.
        let mut b = image();
        b[16..18].copy_from_slice(&3u16.to_le_bytes());
        assert_eq!(parse(&b).unwrap_err(), Error::Unsupported);
        // A PIE whose entry is not inside its executable segment is refused.
        let mut b = pie_image();
        b[24..32].copy_from_slice(&0x8000u64.to_le_bytes());
        assert_eq!(parse(&b).unwrap_err(), Error::Entry);
    }

    #[test]
    fn a_pie_segment_offset_must_be_congruent_with_its_address() {
        // For a PIE both addresses are relative. Append one more LOAD at
        // vaddr/offset 0x3000 (congruent, and beyond the other segments).
        let mut b = pie_image();
        b[56..58].copy_from_slice(&4u16.to_le_bytes());
        let ph = 232;
        b[ph..ph + 4].copy_from_slice(&1u32.to_le_bytes());
        b[ph + 4..ph + 8].copy_from_slice(&5u32.to_le_bytes());
        b[ph + 8..ph + 16].copy_from_slice(&0x3000u64.to_le_bytes());
        b[ph + 16..ph + 24].copy_from_slice(&0x3000u64.to_le_bytes());
        b[ph + 32..ph + 40].copy_from_slice(&0u64.to_le_bytes());
        b[ph + 40..ph + 48].copy_from_slice(&0x1000u64.to_le_bytes());
        b.resize(0x4000, 0);
        assert!(parse(&b).is_ok());
        // A page-aligned file offset is required for every LOAD.
        b[ph + 8..ph + 16].copy_from_slice(&0x3001u64.to_le_bytes());
        assert_eq!(parse(&b).unwrap_err(), Error::Address);
    }

    #[test]
    fn relro_is_bounded_to_a_writable_load() {
        // Append a PT_GNU_RELRO header over the PIE's writable data segment.
        let mut b = pie_image();
        b[56..58].copy_from_slice(&4u16.to_le_bytes());
        let relro = 232;
        b[relro..relro + 4].copy_from_slice(&0x6474_e552u32.to_le_bytes());
        b[relro + 16..relro + 24].copy_from_slice(&0x1000u64.to_le_bytes());
        b[relro + 40..relro + 48].copy_from_slice(&0x100u64.to_le_bytes());
        let e = parse(&b).unwrap();
        assert_eq!(e.relro, Some((0x1000, 1)));

        // A partial page is rounded out; the loader protects whole pages.
        b[relro + 16..relro + 24].copy_from_slice(&0x1008u64.to_le_bytes());
        b[relro + 40..relro + 48].copy_from_slice(&0x8u64.to_le_bytes());
        assert_eq!(parse(&b).unwrap().relro, Some((0x1000, 1)));

        // A range outside the writable segment, or one that names the
        // read-only text segment, is refused rather than clamped.
        b[relro + 16..relro + 24].copy_from_slice(&0x3000u64.to_le_bytes());
        b[relro + 40..relro + 48].copy_from_slice(&0x100u64.to_le_bytes());
        assert_eq!(parse(&b).unwrap_err(), Error::Address);
        b[relro + 16..relro + 24].copy_from_slice(&0u64.to_le_bytes());
        assert_eq!(parse(&b).unwrap_err(), Error::Address);

        // An overflowing end is an address error, not a wrapping range.
        b[relro + 16..relro + 24].copy_from_slice(&0x1000u64.to_le_bytes());
        b[relro + 40..relro + 48].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(parse(&b).unwrap_err(), Error::Address);
    }

    #[test]
    fn every_truncated_header_is_rejected() {
        let b = image();
        for n in 0..120 {
            assert!(parse(&b[..n]).is_err());
        }
    }

    #[test]
    fn rejects_privilege_and_overflow() {
        for addr in [0, 0xffff_ffff_8000_0000, u64::MAX - 4095, USER_IMAGE_END] {
            let mut b = image();
            b[80..88].copy_from_slice(&addr.to_le_bytes());
            assert_eq!(parse(&b).unwrap_err(), Error::Address);
        }
    }

    #[test]
    fn rejects_writable_code_and_unbacked_entry() {
        let mut b = image();
        b[68] = 7;
        assert_eq!(parse(&b).unwrap_err(), Error::Permissions);
        b[68] = 6;
        assert_eq!(parse(&b).unwrap_err(), Error::Entry);
    }

    #[test]
    fn rejects_filesz_memsz_bounds() {
        let mut b = image();
        b[96..104].copy_from_slice(&4097u64.to_le_bytes());
        assert_eq!(parse(&b).unwrap_err(), Error::Truncated);
        let mut b = image();
        b[32..40].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(parse(&b).unwrap_err(), Error::Truncated);
    }

    #[test]
    fn rejects_overlapping_page_ranges() {
        let mut b = image();
        b[56..58].copy_from_slice(&2u16.to_le_bytes());
        let ph = b[64..120].to_vec();
        b[120..176].copy_from_slice(&ph);
        assert_eq!(parse(&b).unwrap_err(), Error::Overlap);
    }

    #[test]
    fn rejects_unaligned_and_oversized_images() {
        let mut b = image();
        b[80] = 1;
        assert_eq!(parse(&b).unwrap_err(), Error::Address);
        let mut b = image();
        b[104..112].copy_from_slice(&(MAX_IMAGE_BYTES + 1).to_le_bytes());
        assert_eq!(parse(&b).unwrap_err(), Error::TooLarge);
    }

    #[test]
    fn mutated_headers_never_panic() {
        let b = image();
        for i in 0..176 {
            for value in [0, 1, 127, 255] {
                let mut sample = b.clone();
                sample[i] = value;
                let _ = parse(&sample);
            }
        }
    }

    #[test]
    fn gnu_stack_size_selects_the_stack_and_is_bounded() {
        let stack_header = |flags: u32, memsz: u64| {
            let mut b = image();
            b[56..58].copy_from_slice(&2u16.to_le_bytes());
            let ph = 120;
            b[ph..ph + 4].copy_from_slice(&0x6474_e551u32.to_le_bytes());
            b[ph + 4..ph + 8].copy_from_slice(&flags.to_le_bytes());
            b[ph + 40..ph + 48].copy_from_slice(&memsz.to_le_bytes());
            b
        };
        assert_eq!(parse(&stack_header(6, 0)).unwrap().stack_bytes, None, "zero means the default");
        assert_eq!(parse(&stack_header(6, 256 * 1024)).unwrap().stack_bytes, Some(256 * 1024));
        assert_eq!(parse(&stack_header(6, 20_000)).unwrap().stack_bytes, Some(20_480), "rounded up to pages");
        assert_eq!(parse(&stack_header(6, MIN_STACK_BYTES - 1)).unwrap_err(), Error::TooLarge);
        assert_eq!(parse(&stack_header(6, MAX_STACK_BYTES + 1)).unwrap_err(), Error::TooLarge);
        assert_eq!(parse(&stack_header(6, u64::MAX)).unwrap_err(), Error::TooLarge);
        assert_eq!(parse(&stack_header(7, 65536)).unwrap_err(), Error::Permissions, "executable stacks stay refused");
    }

    #[test]
    fn parses_a_bounded_initial_exec_tls_image() {
        let mut b = image();
        b[56..58].copy_from_slice(&2u16.to_le_bytes());
        let ph = 120;
        b[ph..ph + 4].copy_from_slice(&7u32.to_le_bytes());
        b[ph + 8..ph + 16].copy_from_slice(&8192u64.to_le_bytes());
        b[ph + 16..ph + 24].copy_from_slice(&0x0060_0000u64.to_le_bytes());
        b[ph + 32..ph + 40].copy_from_slice(&8u64.to_le_bytes());
        b[ph + 40..ph + 48].copy_from_slice(&24u64.to_le_bytes());
        b[ph + 48..ph + 56].copy_from_slice(&16u64.to_le_bytes());
        b.extend_from_slice(&[0u8; 8]);
        let e = parse(&b).unwrap();
        let tls = e.tls.unwrap();
        assert_eq!((tls.vaddr, tls.memory_size, tls.align), (0x60_0000, 24, 16));
        assert_eq!(tls.data, &[0u8; 8]);
    }

    #[test]
    fn pt_dynamic_is_data_without_an_interpreter() {
        let mut b = image();
        b[56..58].copy_from_slice(&2u16.to_le_bytes());
        b[120..124].copy_from_slice(&2u32.to_le_bytes());
        assert!(parse(&b).is_ok());
    }

    #[test]
    fn an_interpreter_path_must_be_the_system_one() {
        let with_interp = |path: &[u8]| {
            let mut b = image();
            b[56..58].copy_from_slice(&2u16.to_le_bytes());
            let ph = 120;
            b[ph..ph + 4].copy_from_slice(&3u32.to_le_bytes());
            // The path lives at file offset 0x800, inside the first LOAD page
            // and clear of the ELF and program headers.
            let at = 0x800;
            b[at..at + path.len()].copy_from_slice(path);
            b[at + path.len()] = 0;
            b[ph + 8..ph + 16].copy_from_slice(&(at as u64).to_le_bytes());
            b[ph + 32..ph + 40].copy_from_slice(&((path.len() + 1) as u64).to_le_bytes());
            b[ph + 40..ph + 48].copy_from_slice(&((path.len() + 1) as u64).to_le_bytes());
            b
        };
        assert_eq!(parse(&with_interp(SYSTEM_INTERP)).unwrap().interp, Some(SYSTEM_INTERP));
        for bad in [&b"/bin/ld.so"[..], b"lib/ld-stoatos.so", b"/lib/../ld-stoatos.so", b"/lib//ld-stoatos.so", b""] {
            assert_eq!(parse(&with_interp(bad)).unwrap_err(), Error::Unsupported, "{bad:?}");
        }
        // The interpreter image itself may never request an interpreter.
        assert!(parse_interpreter(&with_interp(SYSTEM_INTERP)).is_err());
    }

    #[test]
    fn a_static_pie_may_only_carry_relative_relocations() {
        // Three LOADs: text at 0 (page 0), writable data at 0x2000 (page 2) and
        // the dynamic tables at 0x3000 (page 3). PT_DYNAMIC points at the
        // relocation table; one RELATIVE entry targets the writable page.
        let mut b = vec![0u8; 0x4000];
        b[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        b[16..18].copy_from_slice(&3u16.to_le_bytes());
        b[18..20].copy_from_slice(&62u16.to_le_bytes());
        b[20..24].copy_from_slice(&1u32.to_le_bytes());
        b[24..32].copy_from_slice(&0x800u64.to_le_bytes());
        b[32..40].copy_from_slice(&64u64.to_le_bytes());
        b[52..54].copy_from_slice(&64u16.to_le_bytes());
        b[54..56].copy_from_slice(&56u16.to_le_bytes());
        b[56..58].copy_from_slice(&4u16.to_le_bytes());
        let mut load = |index: usize, vaddr: u64, offset: u64, memsz: u64, flags: u32| {
            let ph = 64 + index * 56;
            b[ph..ph + 4].copy_from_slice(&1u32.to_le_bytes());
            b[ph + 4..ph + 8].copy_from_slice(&flags.to_le_bytes());
            b[ph + 8..ph + 16].copy_from_slice(&offset.to_le_bytes());
            b[ph + 16..ph + 24].copy_from_slice(&vaddr.to_le_bytes());
            b[ph + 32..ph + 40].copy_from_slice(&(memsz.min(0x1000)).to_le_bytes());
            b[ph + 40..ph + 48].copy_from_slice(&memsz.to_le_bytes());
        };
        load(0, 0, 0, 0x1000, 5);
        load(1, 0x2000, 0x2000, 0x1000, 6);
        load(2, 0x3000, 0x3000, 0x1000, 6);
        // PT_DYNAMIC (inside LOAD 2), pointing at 0x3100.
        let ph = 64 + 3 * 56;
        b[ph..ph + 4].copy_from_slice(&2u32.to_le_bytes());
        b[ph + 16..ph + 24].copy_from_slice(&0x3000u64.to_le_bytes());
        b[ph + 40..ph + 48].copy_from_slice(&48u64.to_le_bytes());
        // DT_RELA 0x3100, DT_RELASZ 24, DT_NULL.
        b[0x3000..0x3008].copy_from_slice(&7u64.to_le_bytes());
        b[0x3008..0x3010].copy_from_slice(&0x3100u64.to_le_bytes());
        b[0x3010..0x3018].copy_from_slice(&8u64.to_le_bytes());
        b[0x3018..0x3020].copy_from_slice(&24u64.to_le_bytes());
        // One RELATIVE entry targeting 0x2000.
        b[0x3100..0x3108].copy_from_slice(&0x2000u64.to_le_bytes());
        b[0x3108..0x3110].copy_from_slice(&8u64.to_le_bytes());
        b[0x3110..0x3118].copy_from_slice(&0x40u64.to_le_bytes());
        let e = parse(&b).unwrap();
        assert_eq!(e.kind, Kind::Pie);
        // The destination word at 0x2000 is zero; the addend must come from
        // the RELA entry at 0x3110, not from the image.
        assert_eq!(u64_at(&b, 0x2000), Ok(0));
        assert_eq!(e.relative, vec![(0x2000, 0x40)]);
        // A different relocation type is refused.
        b[0x3108..0x3110].copy_from_slice(&1u64.to_le_bytes());
        assert_eq!(parse(&b).unwrap_err(), Error::Unsupported);
        // A relocation outside a writable segment is refused.
        b[0x3108..0x3110].copy_from_slice(&8u64.to_le_bytes());
        b[0x3100..0x3108].copy_from_slice(&0u64.to_le_bytes());
        assert_eq!(parse(&b).unwrap_err(), Error::Address);
    }

    #[test]
    fn relocation_tables_use_file_offsets_not_virtual_addresses() {
        // The writable LOAD has virtual address 0x2000 but file offset 0x3000.
        // Its PT_DYNAMIC and RELA table therefore live at file 0x3100/0x3200,
        // not at their virtual addresses. Reading either at the virtual address
        // would find zeros and silently lose the relocation.
        let mut b = vec![0u8; 0x4000];
        b[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        b[16..18].copy_from_slice(&3u16.to_le_bytes());
        b[18..20].copy_from_slice(&62u16.to_le_bytes());
        b[20..24].copy_from_slice(&1u32.to_le_bytes());
        b[24..32].copy_from_slice(&0x800u64.to_le_bytes());
        b[32..40].copy_from_slice(&64u64.to_le_bytes());
        b[52..54].copy_from_slice(&64u16.to_le_bytes());
        b[54..56].copy_from_slice(&56u16.to_le_bytes());
        b[56..58].copy_from_slice(&3u16.to_le_bytes());
        let mut load = |index: usize, vaddr: u64, offset: u64, memsz: u64, flags: u32| {
            let ph = 64 + index * 56;
            b[ph..ph + 4].copy_from_slice(&1u32.to_le_bytes());
            b[ph + 4..ph + 8].copy_from_slice(&flags.to_le_bytes());
            b[ph + 8..ph + 16].copy_from_slice(&offset.to_le_bytes());
            b[ph + 16..ph + 24].copy_from_slice(&vaddr.to_le_bytes());
            b[ph + 32..ph + 40].copy_from_slice(&(memsz.min(0x1000)).to_le_bytes());
            b[ph + 40..ph + 48].copy_from_slice(&memsz.to_le_bytes());
            b[ph + 48..ph + 56].copy_from_slice(&0x1000u64.to_le_bytes());
        };
        load(0, 0, 0, 0x1000, 5);
        load(1, 0x2000, 0x3000, 0x1000, 6);
        // Only the first 0x800 bytes of the data segment are file-backed; the
        // rest is BSS.
        b[64 + 56 + 32..64 + 56 + 40].copy_from_slice(&0x800u64.to_le_bytes());
        // PT_DYNAMIC at vaddr 0x2100 (file 0x3100).
        let ph = 64 + 2 * 56;
        b[ph..ph + 4].copy_from_slice(&2u32.to_le_bytes());
        b[ph + 8..ph + 16].copy_from_slice(&0x3100u64.to_le_bytes());
        b[ph + 16..ph + 24].copy_from_slice(&0x2100u64.to_le_bytes());
        b[ph + 32..ph + 40].copy_from_slice(&48u64.to_le_bytes());
        b[ph + 40..ph + 48].copy_from_slice(&48u64.to_le_bytes());
        // DT_RELA 0x2200 (file 0x3200), DT_RELASZ 24, DT_NULL.
        b[0x3100..0x3108].copy_from_slice(&7u64.to_le_bytes());
        b[0x3108..0x3110].copy_from_slice(&0x2200u64.to_le_bytes());
        b[0x3110..0x3118].copy_from_slice(&8u64.to_le_bytes());
        b[0x3118..0x3120].copy_from_slice(&24u64.to_le_bytes());
        // One RELATIVE entry targeting 0x2000.
        b[0x3200..0x3208].copy_from_slice(&0x2000u64.to_le_bytes());
        b[0x3208..0x3210].copy_from_slice(&8u64.to_le_bytes());
        b[0x3210..0x3218].copy_from_slice(&0x40u64.to_le_bytes());
        let e = parse(&b).unwrap();
        assert_eq!(e.relative, vec![(0x2000, 0x40)]);
        // A table that starts in the segment's BSS has no file bytes.
        b[0x3108..0x3110].copy_from_slice(&0x2900u64.to_le_bytes());
        assert_eq!(parse(&b).unwrap_err(), Error::Address);
    }

    #[test]
    fn rejects_oversized_or_malformed_tls() {
        let mut b = image();
        b[56..58].copy_from_slice(&2u16.to_le_bytes());
        let ph = 120;
        b[ph..ph + 4].copy_from_slice(&7u32.to_le_bytes());
        b[ph + 32..ph + 40].copy_from_slice(&16u64.to_le_bytes());
        b[ph + 40..ph + 48].copy_from_slice(&8u64.to_le_bytes());
        assert_eq!(parse(&b).unwrap_err(), Error::TooLarge);
        b[ph + 32..ph + 40].copy_from_slice(&0u64.to_le_bytes());
        b[ph + 40..ph + 48].copy_from_slice(&(MAX_TLS_BYTES + 1).to_le_bytes());
        assert_eq!(parse(&b).unwrap_err(), Error::TooLarge);
    }

    #[test]
    fn mutated_images_never_panic() {
        for base in [image(), pie_image()] {
            let mut state = 0x0bad_f00du32;
            for round in 0..4_000usize {
                let mut sample = base.clone();
                for _ in 0..1 + round % 10 {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let at = (state as usize) % sample.len();
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    sample[at] = (state >> 24) as u8;
                }
                if round % 5 == 0 && !sample.is_empty() {
                    sample.truncate((state as usize) % sample.len());
                }
                let _ = parse(&sample);
            }
        }
    }
}
