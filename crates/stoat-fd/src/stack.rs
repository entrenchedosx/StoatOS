//! The System V initial process stack: `argc`, `argv`, `envp` and auxv.
//!
//! At entry the stack pointer addresses `argc` and is 16-byte aligned, as the
//! x86-64 psABI requires. Above it come the `argv` pointers and a null, the
//! `envp` pointers and a null, the auxiliary vector, then the strings. The
//! kernel builds the image here and copies it to the top of the new stack.

use alloc::vec;
use alloc::vec::Vec;
use stoat_protocol::abi::errno::E2BIG;

pub const AT_NULL: u64 = 0;
pub const AT_PHDR: u64 = 3;
pub const AT_PHENT: u64 = 4;
pub const AT_PHNUM: u64 = 5;
pub const AT_PAGESZ: u64 = 6;
pub const AT_BASE: u64 = 7;
pub const AT_ENTRY: u64 = 9;
pub const AT_EXECFN: u64 = 31;
/// StoatOS-private auxiliary vector entries (above the platform-reserved
/// range). They describe the interpreter handoff to the C library.
pub const AT_STOAT_PRELINKED: u64 = 0x7ff0_0001;
pub const AT_STOAT_LINKER: u64 = 0x7ff0_0002;
/// A value for [`AT_EXECFN`] meaning "the first argument string". The address
/// of `argv[0]` is not known until the vector is laid out, so the caller marks
/// the entry and [`build_with_auxv`] fills it in.
pub const EXECFN_AUTO: u64 = u64::MAX;
const PAGE_SIZE: u64 = 4096;

/// The bytes to place at `rsp..top`.
#[derive(Debug, PartialEq, Eq)]
pub struct InitialStack {
    pub rsp: u64,
    pub bytes: Vec<u8>,
}

/// Lays out the stack that ends at `top` (the first address above it).
/// Fails with `E2BIG` if the arguments need more than `limit` bytes.
pub fn build(top: u64, argv: &[&[u8]], envp: &[&[u8]], limit: usize) -> Result<InitialStack, i64> {
    build_with_auxv(top, argv, envp, limit, &[])
}

/// [`build`] with extra auxiliary-vector entries between `AT_PAGESZ` and
/// `AT_NULL`. Duplicate tags are rejected by the caller, not here; an
/// [`AT_EXECFN`] entry whose value is [`EXECFN_AUTO`] receives the address of
/// `argv[0]`.
pub fn build_with_auxv(top: u64, argv: &[&[u8]], envp: &[&[u8]], limit: usize, auxv: &[(u64, u64)]) -> Result<InitialStack, i64> {
    let mut strings = 0usize;
    for item in argv.iter().chain(envp) {
        strings = strings.checked_add(item.len() + 1).ok_or(E2BIG)?;
    }
    // `AT_PAGESZ`, the caller's entries, and the terminating `AT_NULL` pair.
    let auxv_bytes = (2 + auxv.len()) * 16;
    let vectors = 8 + (argv.len() + 1) * 8 + (envp.len() + 1) * 8 + auxv_bytes;
    let total_estimate = strings.checked_add(vectors).and_then(|n| n.checked_add(32)).ok_or(E2BIG)?;
    if total_estimate > limit || total_estimate as u64 >= top {
        return Err(E2BIG);
    }
    let strings_start = top - strings as u64;
    let rsp = ((strings_start & !15) - vectors as u64) & !15;
    let size = (top - rsp) as usize;
    let mut bytes = vec![0u8; size];
    let at = |address: u64| (address - rsp) as usize;
    let put_u64 = |bytes: &mut Vec<u8>, address: u64, value: u64| {
        let i = at(address);
        bytes[i..i + 8].copy_from_slice(&value.to_le_bytes());
    };

    let mut cursor = strings_start;
    let mut pointers = Vec::with_capacity(argv.len() + envp.len());
    for item in argv.iter().chain(envp) {
        let i = at(cursor);
        bytes[i..i + item.len()].copy_from_slice(item);
        pointers.push(cursor);
        cursor += item.len() as u64 + 1;
    }
    let (arg_pointers, env_pointers) = pointers.split_at(argv.len());

    let mut slot = rsp;
    put_u64(&mut bytes, slot, argv.len() as u64);
    slot += 8;
    for &p in arg_pointers {
        put_u64(&mut bytes, slot, p);
        slot += 8;
    }
    slot += 8; // argv terminator (already zero)
    for &p in env_pointers {
        put_u64(&mut bytes, slot, p);
        slot += 8;
    }
    slot += 8; // envp terminator
    put_u64(&mut bytes, slot, AT_PAGESZ);
    put_u64(&mut bytes, slot + 8, PAGE_SIZE);
    slot += 16;
    let argv0 = if argv.is_empty() { 0 } else { strings_start };
    for &(tag, value) in auxv {
        put_u64(&mut bytes, slot, tag);
        put_u64(&mut bytes, slot + 8, if tag == AT_EXECFN && value == EXECFN_AUTO { argv0 } else { value });
        slot += 16;
    }
    // The final AT_NULL pair is the zero fill that is already in place.
    debug_assert!(slot + 16 <= strings_start & !15, "vectors must end below the strings");
    Ok(InitialStack { rsp, bytes })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOP: u64 = 0x7fff_0000;

    fn word(stack: &InitialStack, address: u64) -> u64 {
        let i = (address - stack.rsp) as usize;
        u64::from_le_bytes(stack.bytes[i..i + 8].try_into().unwrap())
    }

    fn c_string(stack: &InitialStack, address: u64) -> Vec<u8> {
        let start = (address - stack.rsp) as usize;
        let end = start + stack.bytes[start..].iter().position(|&b| b == 0).expect("terminated");
        stack.bytes[start..end].to_vec()
    }

    #[test]
    fn the_stack_pointer_is_sixteen_byte_aligned_for_every_shape() {
        for argc in 0..9 {
            for envc in 0..9 {
                let argv: Vec<Vec<u8>> = (0..argc).map(|i| vec![b'a'; i * 3 + 1]).collect();
                let envp: Vec<Vec<u8>> = (0..envc).map(|i| vec![b'e'; i * 5 + 2]).collect();
                let argv: Vec<&[u8]> = argv.iter().map(Vec::as_slice).collect();
                let envp: Vec<&[u8]> = envp.iter().map(Vec::as_slice).collect();
                let stack = build(TOP, &argv, &envp, 4096).unwrap();
                assert_eq!(stack.rsp % 16, 0, "argc={argc} envc={envc}");
                assert_eq!(stack.rsp + stack.bytes.len() as u64, TOP);
            }
        }
    }

    #[test]
    fn argc_argv_envp_and_auxv_are_laid_out_as_the_psabi_requires() {
        let stack = build(TOP, &[b"/bin/prog", b"--flag", b"x y"], &[b"HOME=/home/stoat", b"A=b"], 4096).unwrap();
        assert_eq!(word(&stack, stack.rsp), 3);
        let argv = stack.rsp + 8;
        let strings: Vec<Vec<u8>> = (0..3).map(|i| c_string(&stack, word(&stack, argv + i * 8))).collect();
        assert_eq!(strings, [b"/bin/prog".to_vec(), b"--flag".to_vec(), b"x y".to_vec()]);
        assert_eq!(word(&stack, argv + 3 * 8), 0, "argv is null terminated");
        let envp = argv + 4 * 8;
        assert_eq!(c_string(&stack, word(&stack, envp)), b"HOME=/home/stoat");
        assert_eq!(c_string(&stack, word(&stack, envp + 8)), b"A=b");
        assert_eq!(word(&stack, envp + 16), 0, "envp is null terminated");
        let auxv = envp + 24;
        assert_eq!((word(&stack, auxv), word(&stack, auxv + 8)), (AT_PAGESZ, 4096));
        assert_eq!((word(&stack, auxv + 16), word(&stack, auxv + 24)), (AT_NULL, 0));
        // Every pointer lies inside the image and above the vectors.
        for p in [word(&stack, argv), word(&stack, envp + 8)] {
            assert!(p >= stack.rsp && p < TOP);
        }
    }

    #[test]
    fn empty_arguments_and_empty_strings_are_representable() {
        let stack = build(TOP, &[], &[], 4096).unwrap();
        assert_eq!(word(&stack, stack.rsp), 0);
        assert_eq!(word(&stack, stack.rsp + 8), 0, "argv terminator");
        assert_eq!(word(&stack, stack.rsp + 16), 0, "envp terminator");
        let stack = build(TOP, &[b"", b""], &[b""], 4096).unwrap();
        assert_eq!(word(&stack, stack.rsp), 2);
        assert_eq!(c_string(&stack, word(&stack, stack.rsp + 8)), b"");
    }

    #[test]
    fn oversized_arguments_are_rejected_not_truncated() {
        let big = vec![b'x'; 5000];
        assert_eq!(build(TOP, &[&big], &[], 4096), Err(E2BIG));
        assert!(build(TOP, &[&big], &[], 8192).is_ok());
        assert_eq!(build(100, &[&big], &[], usize::MAX), Err(E2BIG), "larger than the stack itself");
        let many: Vec<&[u8]> = (0..1000).map(|_| &b"a"[..]).collect();
        assert_eq!(build(TOP, &many, &many, 4096), Err(E2BIG));
    }

    #[test]
    fn auxv_entries_precede_at_null_and_execfn_auto_points_at_argv0() {
        let stack = build_with_auxv(
            TOP,
            &[b"/bin/prog", b"a"],
            &[b"E=1"],
            4096,
            &[(AT_PHDR, 0x1234), (AT_PHNUM, 7), (AT_EXECFN, EXECFN_AUTO), (AT_STOAT_PRELINKED, 1)],
        )
        .unwrap();
        assert_eq!(stack.rsp % 16, 0);
        let argv = stack.rsp + 8;
        let envp = argv + 3 * 8;
        assert_eq!(word(&stack, envp + 8), 0, "envp is null terminated");
        let auxv = envp + 16;
        let entries: Vec<(u64, u64)> = (0..5).map(|i| (word(&stack, auxv + i * 16), word(&stack, auxv + i * 16 + 8))).collect();
        assert_eq!(entries[0], (AT_PAGESZ, 4096));
        assert_eq!(entries[1], (AT_PHDR, 0x1234));
        assert_eq!(entries[2], (AT_PHNUM, 7));
        assert_eq!(entries[3].0, AT_EXECFN);
        assert_eq!(entries[3].1, word(&stack, argv), "AT_EXECFN is argv[0]");
        assert_eq!(entries[4], (AT_STOAT_PRELINKED, 1));
        assert_eq!((word(&stack, auxv + 5 * 16), word(&stack, auxv + 5 * 16 + 8)), (AT_NULL, 0));
        let _ = (PAGE_SIZE, AT_BASE, AT_ENTRY, AT_PHENT, AT_STOAT_LINKER);
    }

    #[test]
    fn strings_never_overlap_the_pointer_vectors() {
        let stack = build(TOP, &[b"aaaaaaaaaaaaaaaaaaaa", b"b"], &[b"c=d"], 4096).unwrap();
        let first = word(&stack, stack.rsp + 8);
        let vector_end = stack.rsp + 8 + 3 * 8 + 2 * 8 + 32;
        assert!(first >= vector_end, "strings start at {first:#x}, vectors end at {vector_end:#x}");
    }
}
