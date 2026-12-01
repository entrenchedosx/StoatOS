//! `cargo xtask elf-inspect --path <file>`: reports what the StoatOS loaders
//! (the kernel's static ELF loader and the in-process dynamic linker in
//! userland/libc/src/dlfcn.c) would do with an ELF64 file, and everything they
//! would refuse. It never executes the file.

use std::collections::BTreeMap;
use std::path::Path;

use crate::util::{Result, err};

fn u16_at(d: &[u8], at: usize) -> Result<u64> {
    d.get(at..at + 2).map(|b| u64::from(u16::from_le_bytes([b[0], b[1]]))).ok_or_else(|| "truncated ELF".into())
}
fn u32_at(d: &[u8], at: usize) -> Result<u64> {
    d.get(at..at + 4).map(|b| u64::from(u32::from_le_bytes(b.try_into().unwrap()))).ok_or_else(|| "truncated ELF".into())
}
fn u64_at(d: &[u8], at: usize) -> Result<u64> {
    d.get(at..at + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap())).ok_or_else(|| "truncated ELF".into())
}

/// x86-64 relocation types: name and whether the dynamic linker applies it.
fn reloc_name(kind: u64) -> (&'static str, bool) {
    match kind {
        0 => ("R_X86_64_NONE", true),
        1 => ("R_X86_64_64", true),
        2 => ("R_X86_64_PC32", false),
        5 => ("R_X86_64_COPY", true),
        6 => ("R_X86_64_GLOB_DAT", true),
        7 => ("R_X86_64_JUMP_SLOT", true),
        8 => ("R_X86_64_RELATIVE", true),
        16 => ("R_X86_64_DTPMOD64", true),
        17 => ("R_X86_64_DTPOFF64", true),
        18 => ("R_X86_64_TPOFF64", false),
        37 => ("R_X86_64_IRELATIVE", false),
        _ => ("(unknown)", false),
    }
}

pub fn run(path: &Path) -> Result<()> {
    let data = std::fs::read(path)?;
    if data.get(..7) != Some(b"\x7fELF\x02\x01\x01") {
        return err(format!("{}: not a little-endian ELF64", path.display()));
    }
    let kind = u16_at(&data, 16)?;
    let machine = u16_at(&data, 18)?;
    let entry = u64_at(&data, 24)?;
    let (table, count) = (u64_at(&data, 32)? as usize, u16_at(&data, 56)? as usize);
    println!("file:       {}", path.display());
    println!(
        "type:       {} ({})",
        kind,
        match kind {
            2 => "ET_EXEC",
            3 => "ET_DYN",
            _ => "other",
        }
    );
    println!("machine:    {} ({})", machine, if machine == 62 { "x86-64" } else { "NOT x86-64" });
    println!("entry:      {entry:#x}");
    let mut problems: Vec<String> = Vec::new();
    if machine != 62 {
        problems.push("machine is not x86-64".into());
    }
    let mut interp = None;
    let mut dynamic = None;
    let mut loads: Vec<(u64, u64, u64, u64, u64)> = Vec::new();
    let mut tls = None;
    for i in 0..count {
        let ph = table + i * 56;
        let (t, flags, off, vaddr, filesz, memsz) = (
            u32_at(&data, ph)?,
            u32_at(&data, ph + 4)?,
            u64_at(&data, ph + 8)?,
            u64_at(&data, ph + 16)?,
            u64_at(&data, ph + 32)?,
            u64_at(&data, ph + 40)?,
        );
        match t {
            1 => {
                loads.push((vaddr, memsz, flags, off, filesz));
                if flags & 3 == 3 {
                    problems.push(format!("LOAD segment {i} is writable and executable (W^X violation)"));
                }
            }
            2 => dynamic = Some((off as usize, filesz as usize, vaddr)),
            3 => interp = Some((off as usize, filesz as usize)),
            7 => tls = Some((vaddr, filesz, memsz)),
            0x6474_e551 => {
                if flags & 1 != 0 {
                    problems.push("executable stack requested".into());
                }
                // Mirror stoat_elf's bounds: a zero size means "no preference".
                if memsz != 0 && !(16 * 1024..=512 * 1024).contains(&memsz) {
                    problems.push(format!("stack request of {memsz} bytes is outside 16 KiB..512 KiB"));
                }
            }
            _ => {}
        }
    }
    println!("segments:");
    for (vaddr, memsz, flags, off, filesz) in &loads {
        let f = format!(
            "{}{}{}",
            if flags & 4 != 0 { 'r' } else { '-' },
            if flags & 2 != 0 { 'w' } else { '-' },
            if flags & 1 != 0 { 'x' } else { '-' }
        );
        println!("  LOAD {f} vaddr={vaddr:#x} memsz={memsz:#x} file_off={off:#x} filesz={filesz:#x}");
    }
    match tls {
        Some((vaddr, filesz, memsz)) => println!(
            "TLS:        template at {vaddr:#x}, file {filesz:#x}, memory {memsz:#x} ({})",
            if kind == 2 { "initial-exec static block, kernel loader" } else { "general-dynamic, __tls_get_addr" }
        ),
        None => println!("TLS:        none"),
    }
    match interp {
        Some((off, len)) => {
            let name = String::from_utf8_lossy(data.get(off..off + len).unwrap_or_default()).trim_end_matches('\0').to_string();
            println!("interpreter: {name}");
            problems.push("PT_INTERP: the kernel never launches an interpreter; the dynamic linker is part of the C library".into());
        }
        None => println!("interpreter: none (correct for StoatOS)"),
    }
    let vaddr_to_off =
        |v: u64| loads.iter().find(|(va, _, _, _, fsz)| v >= *va && v < va + fsz).map(|(va, _, _, off, _)| (off + (v - va)) as usize);
    if let Some((off, size, _)) = dynamic {
        let mut needed_offsets = Vec::new();
        let (mut strtab, mut rela, mut relasz, mut jmprel, mut pltsz, mut soname, mut textrel) =
            (0u64, 0u64, 0u64, 0u64, 0u64, None, false);
        let mut has_hash = false;
        let mut has_gnu_hash = false;
        for e in 0..size / 16 {
            let (tag, value) = (u64_at(&data, off + e * 16)?, u64_at(&data, off + e * 16 + 8)?);
            match tag {
                0 => break,
                1 => needed_offsets.push(value),
                5 => strtab = value,
                7 => rela = value,
                8 => relasz = value,
                14 => soname = Some(value),
                22 => textrel = true,
                23 => jmprel = value,
                2 => pltsz = value,
                4 => has_hash = true,
                0x6fff_fef5 => has_gnu_hash = true,
                _ => {}
            }
        }
        let string_at = |o: u64| -> String {
            vaddr_to_off(strtab + o)
                .map(|s| data[s..].iter().take_while(|&&b| b != 0).map(|&b| b as char).collect())
                .unwrap_or_else(|| "(unreadable)".into())
        };
        if let Some(s) = soname {
            println!("soname:     {}", string_at(s));
        }
        println!(
            "needed:     {}",
            if needed_offsets.is_empty() {
                "(none)".into()
            } else {
                needed_offsets.iter().map(|&o| string_at(o)).collect::<Vec<_>>().join(", ")
            }
        );
        println!(
            "symbol hash: {}",
            match (has_hash, has_gnu_hash) {
                (true, _) => "DT_HASH (supported)",
                (false, true) => "DT_GNU_HASH only (the dynamic linker needs DT_HASH: --hash-style=sysv)",
                _ => "none",
            }
        );
        if !has_hash && has_gnu_hash {
            problems.push("only DT_GNU_HASH present; link with --hash-style=sysv".into());
        }
        if textrel {
            problems.push("DT_TEXTREL: text relocations are refused".into());
        }
        let mut histogram: BTreeMap<u64, usize> = BTreeMap::new();
        for (table_addr, table_size) in [(rela, relasz), (jmprel, pltsz)] {
            if table_size == 0 {
                continue;
            }
            let Some(start) = vaddr_to_off(table_addr) else {
                problems.push("relocation table outside any LOAD segment".into());
                continue;
            };
            for r in 0..(table_size as usize / 24) {
                *histogram.entry(u64_at(&data, start + r * 24 + 8)? & 0xffff_ffff).or_default() += 1;
            }
        }
        println!("relocations:");
        for (t, n) in &histogram {
            let (name, ok) = reloc_name(*t);
            println!("  {n:5} x {name} ({t}) {}", if ok { "supported" } else { "UNSUPPORTED" });
            if !ok {
                problems.push(format!("relocation type {t} ({name}) is not supported by the dynamic linker"));
            }
        }
        if histogram.is_empty() {
            println!("  (none)");
        }
        if kind == 3 {
            let (lo, _) = loads.iter().fold((u64::MAX, 0), |(lo, hi), (va, ms, ..)| (lo.min(*va), hi.max(va + ms)));
            if lo != 0 {
                problems.push("shared object does not start at address 0".into());
            }
        }
    } else {
        println!("dynamic:    none (static executable)");
    }
    if kind == 3 && dynamic.is_none() {
        problems.push("ET_DYN without PT_DYNAMIC".into());
    }
    if kind == 2 {
        let (lo, hi) = loads.iter().fold((u64::MAX, 0), |(lo, hi), (va, ms, ..)| (lo.min(*va), hi.max(va + ms)));
        if lo < 0x40_0000 || hi > 0x4000_0000 {
            problems.push(format!("ET_EXEC image {lo:#x}..{hi:#x} lies outside the kernel's window 0x400000..0x40000000"));
        }
    }
    if problems.is_empty() {
        println!("verdict:    loadable by StoatOS");
        Ok(())
    } else {
        println!("verdict:    NOT loadable");
        for p in &problems {
            println!("  - {p}");
        }
        err(format!("{} problem(s)", problems.len()))
    }
}
