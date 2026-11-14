//! Bounded ELF64 executable validation for TigerOS ABI v1.
//!
//! This crate never trusts native structure casts or offsets from the file.
//! It validates the complete image before the kernel allocates process pages.
#![no_std]

extern crate alloc;
use alloc::vec::Vec;

pub const USER_IMAGE_START: u64 = 0x0040_0000;
pub const USER_IMAGE_END: u64 = 0x4000_0000;
pub const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_TLS_BYTES: u64 = 1024 * 1024;
/// Bounds of a `PT_GNU_STACK` size request. The upper limit keeps the main
/// stack clear of the thread-stack slots below `0x7ff00000`.
pub const MIN_STACK_BYTES: u64 = 16 * 1024;
pub const MAX_STACK_BYTES: u64 = 512 * 1024;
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
    pub fn pages(&self) -> u64 {
        self.memory_size.div_ceil(PAGE)
    }
}

#[derive(Debug)]
pub struct Executable<'a> {
    pub entry: u64,
    pub segments: Vec<Segment<'a>>,
    /// Initial-exec TLS template (`PT_TLS`), if the image has one.
    pub tls: Option<TlsSegment<'a>>,
    /// Main-stack size requested by `PT_GNU_STACK` (`-z stack-size=`), rounded up
    /// to whole pages. `None` selects the kernel default.
    pub stack_bytes: Option<u64>,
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

/// Validate an x86-64, static, little-endian ET_EXEC image.
///
/// Each LOAD begins on a page boundary and is readable, W^X, non-overlapping,
/// below the reserved heap/stack windows, and backed by at most 16 MiB of RAM.
pub fn parse(data: &[u8]) -> Result<Executable<'_>, Error> {
    let header = bytes(data, 0, 64)?;
    if &header[..7] != b"\x7fELF\x02\x01\x01" || header[7] != 0 || u16_at(data, 52)? != 64 {
        return Err(Error::Header);
    }
    if u16_at(data, 16)? != 2 || u16_at(data, 18)? != 62 || u32_at(data, 20)? != 1 || u16_at(data, 54)? != 56 {
        return Err(Error::Unsupported);
    }
    let count = usize::from(u16_at(data, 56)?);
    if count == 0 || count > 32 {
        return Err(Error::TooLarge);
    }
    let table = usize::try_from(u64_at(data, 32)?).map_err(|_| Error::Truncated)?;
    bytes(data, table, count * 56)?;
    let mut segments: Vec<Segment<'_>> = Vec::new();
    let mut tls = None;
    let mut stack_bytes = None;
    let mut total = 0u64;
    for i in 0..count {
        let ph = table + i * 56;
        let kind = u32_at(data, ph)?;
        // PT_INTERP is refused: the kernel never launches an interpreter. A
        // PT_DYNAMIC segment is only data inside a writable LOAD segment; the
        // in-process dynamic linker (userland/libc/src/dlfcn.c) consumes it.
        if kind == 3 {
            return Err(Error::Unsupported);
        }
        if kind == 0x6474_e551 {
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
        }
        if kind == 7 {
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
        if kind != 1 {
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
        if vaddr < USER_IMAGE_START
            || end > USER_IMAGE_END
            || !vaddr.is_multiple_of(PAGE)
            || !offset.is_multiple_of(PAGE)
            || align > 0 && (!align.is_power_of_two() || vaddr % align != offset % align)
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
        segments.push(Segment { vaddr, memory_size: memsz, flags, data: contents });
    }
    let entry = u64_at(data, 24)?;
    if !segments.iter().any(|s| s.executable() && entry >= s.vaddr && entry < s.vaddr + s.memory_size) {
        return Err(Error::Entry);
    }
    Ok(Executable { entry, segments, tls, stack_bytes })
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
        b[72..80].copy_from_slice(&4096u64.to_le_bytes());
        b[80..88].copy_from_slice(&USER_IMAGE_START.to_le_bytes());
        b[96..104].copy_from_slice(&1u64.to_le_bytes());
        b[104..112].copy_from_slice(&4096u64.to_le_bytes());
        b[112..120].copy_from_slice(&4096u64.to_le_bytes());
        b[4096] = 0xc3;
        b
    }
    #[test]
    fn valid_load_and_bss() {
        let b = image();
        let e = parse(&b).unwrap();
        assert_eq!(e.entry, USER_IMAGE_START);
        assert_eq!(e.segments[0].data, &[0xc3]);
        assert_eq!(e.segments[0].memory_size, 4096);
        assert!(!e.segments[0].writable());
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
    fn rejects_filesz_memsz_bounds_and_dynamic() {
        let mut b = image();
        b[96..104].copy_from_slice(&4097u64.to_le_bytes());
        assert_eq!(parse(&b).unwrap_err(), Error::Truncated);
        let mut b = image();
        b[64] = 3;
        assert_eq!(parse(&b).unwrap_err(), Error::Unsupported);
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
    fn pt_dynamic_is_data_but_pt_interp_is_refused() {
        // A dynamically linked executable carries PT_DYNAMIC inside a LOAD
        // segment; the in-process dynamic linker consumes it, so the kernel
        // loader accepts it. An interpreter request is never honoured.
        let mut b = image();
        b[56..58].copy_from_slice(&2u16.to_le_bytes());
        b[120..124].copy_from_slice(&2u32.to_le_bytes());
        assert!(parse(&b).is_ok());
        b[120..124].copy_from_slice(&3u32.to_le_bytes());
        assert_eq!(parse(&b).unwrap_err(), Error::Unsupported);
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
        let b = image();
        let mut state = 0x0bad_f00du32;
        for round in 0..4_000usize {
            let mut sample = b.clone();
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
