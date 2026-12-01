//! `cargo xtask firefox-runtime`: the StoatOS 3.0 phase 2 guest suite for the
//! native application runtime (dynamic linking, libc/POSIX, libm, C++, Rust).
//!
//! Every guest test program prints `rt: PASS <check>` / `rt: FAIL <check>`. The
//! expected check names are not listed here: they are read from the test
//! sources (every `rt_check("<name>"` call), so a check that is deleted,
//! skipped or never reached shows up as a missing PASS and fails the suite.
//! The guest is booted headless; `c-rt-runner` starts at boot, runs each test
//! as a separate process, and this harness reads the serial log. Nothing is
//! marked passed unless the guest printed it.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::cbuild;
use crate::qemu;
use crate::smoke::Report;
use crate::util::{self, Result, err};

pub struct Options {
    pub release: bool,
    pub tcg: bool,
    pub memory_mib: u32,
    pub data_mib: u32,
}

/// Test sources whose `rt_check` calls define the expected PASS lines.
const TEST_SOURCES: &[&str] = &["userland/dynprograms", "userland/programs/rt", "userland/rust/rt-rust/src"];

/// Programs started by `rt-runner` (static) in addition to the dynamic ones.
const STATIC_TESTS: &[&str] = &["rt-cxx", "rt-libm", "rt-posix"];

fn evidence_dir() -> PathBuf {
    util::build_dir().join("firefox-runtime")
}

fn read_log(serial: &Path) -> String {
    std::fs::read(serial).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default()
}

fn wait_for(child: &mut std::process::Child, serial: &Path, needle: &str, timeout: Duration) -> Result<()> {
    let started = Instant::now();
    loop {
        let log = read_log(serial);
        if log.contains(needle) {
            return Ok(());
        }
        if log.contains("KERNEL EXCEPTION") || log.contains("KERNEL PANIC") {
            return err("the kernel reported a fatal error before the suite finished");
        }
        if let Some(status) = child.try_wait()? {
            return err(format!("QEMU exited ({status}) before {needle:?} appeared"));
        }
        if started.elapsed() > timeout {
            let tail: Vec<&str> = log.lines().rev().take(8).collect();
            return err(format!(
                "timed out after {:.0} s waiting for {needle:?}; last lines, newest first: {tail:?}",
                started.elapsed().as_secs_f64()
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Every `rt_check("name"` in the test sources, in file order.
fn expected_checks() -> Result<Vec<String>> {
    let root = util::repo_root();
    let mut names = Vec::new();
    for entry in TEST_SOURCES {
        let path = root.join(entry);
        let mut files = Vec::new();
        if path.is_dir() {
            for f in std::fs::read_dir(&path)? {
                files.push(f?.path());
            }
        } else if let Some(dir) = path.parent() {
            let prefix = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
            for f in std::fs::read_dir(dir)? {
                let f = f?.path();
                if f.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&prefix)) {
                    files.push(f);
                }
            }
        }
        files.sort();
        for file in files.iter().filter(|f| f.extension().is_some_and(|e| e == "c" || e == "cpp" || e == "rs")) {
            let text = std::fs::read_to_string(file)?;
            let mut rest = text.as_str();
            while let Some(at) = rest.find("rt_check(\"") {
                rest = &rest[at + 10..];
                if let Some(end) = rest.find('"') {
                    names.push(rest[..end].to_string());
                }
            }
        }
    }
    names.dedup();
    Ok(names)
}

// ---- hostile shared objects, derived from a real library by byte mutation ----

fn u16_at(d: &[u8], at: usize) -> usize {
    u16::from_le_bytes([d[at], d[at + 1]]) as usize
}
fn u32_at(d: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(d[at..at + 4].try_into().unwrap())
}
fn u64_at(d: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(d[at..at + 8].try_into().unwrap())
}

fn phdrs(elf: &[u8]) -> Vec<usize> {
    let (table, count) = (u64_at(elf, 32) as usize, u16_at(elf, 56));
    (0..count).map(|i| table + i * 56).collect()
}

fn vaddr_to_offset(elf: &[u8], vaddr: u64) -> Option<usize> {
    for ph in phdrs(elf) {
        let (kind, offset, start, filesz) = (u32_at(elf, ph), u64_at(elf, ph + 8), u64_at(elf, ph + 16), u64_at(elf, ph + 32));
        if kind == 1 && vaddr >= start && vaddr < start + filesz {
            return Some((offset + (vaddr - start)) as usize);
        }
    }
    None
}

/// File offset of the first relocation record (PLT first, else RELA).
fn first_relocation(elf: &[u8]) -> Result<usize> {
    let dynamic = phdrs(elf).into_iter().find(|&ph| u32_at(elf, ph) == 2).ok_or("library has no PT_DYNAMIC")?;
    let (off, size) = (u64_at(elf, dynamic + 8) as usize, u64_at(elf, dynamic + 32) as usize);
    let (mut rela, mut relasz, mut jmprel, mut pltsz) = (0, 0, 0, 0);
    for entry in 0..size / 16 {
        let (tag, value) = (u64_at(elf, off + entry * 16), u64_at(elf, off + entry * 16 + 8));
        match tag {
            7 => rela = value,
            8 => relasz = value,
            23 => jmprel = value,
            2 => pltsz = value,
            _ => {}
        }
    }
    let (vaddr, _) = if pltsz > 0 { (jmprel, pltsz) } else { (rela, relasz) };
    vaddr_to_offset(elf, vaddr).ok_or_else(|| "relocation table outside the file".into())
}

/// The malformed libraries the guest must refuse, each a one-field mutation of
/// a real, working library so that the *only* defect is the intended one.
fn hostile_libraries(good: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    let mut out = Vec::new();
    out.push(("libbad-truncated.so".to_string(), good[..good.len() / 3].to_vec()));
    let mut magic = good.to_vec();
    magic[1] = b'X';
    out.push(("libbad-magic.so".into(), magic));
    let mut exec = good.to_vec();
    exec[16] = 2;
    out.push(("libbad-exec.so".into(), exec));
    let mut wx = good.to_vec();
    let rw = phdrs(&wx).into_iter().find(|&ph| u32_at(&wx, ph) == 1 && u32_at(&wx, ph + 4) == 6).ok_or("no RW segment to mutate")?;
    wx[rw + 4] = 7;
    out.push(("libbad-wx.so".into(), wx));
    let record = first_relocation(good)?;
    let mut reloc = good.to_vec();
    reloc[record..record + 8].copy_from_slice(&0x7fff_0000u64.to_le_bytes());
    out.push(("libbad-reloc.so".into(), reloc));
    let mut symindex = good.to_vec();
    symindex[record + 8..record + 16].copy_from_slice(&((0x0fff_ffffu64 << 32) | 7).to_le_bytes());
    out.push(("libbad-symindex.so".into(), symindex));
    let mut badreloc = good.to_vec();
    badreloc[record + 8..record + 16].copy_from_slice(&((1u64 << 32) | 0x7777).to_le_bytes());
    out.push(("libbad-badreloc.so".into(), badreloc));
    Ok(out)
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let toolchain = cbuild::Toolchain::find()?;
    println!("C toolchain: {}", toolchain.describe());
    let libc = cbuild::build_libc(&toolchain)?;
    let mut programs = cbuild::build_named(&toolchain, &libc, &["rt-runner"])?;
    let mut names = vec!["rt-runner".to_string()];
    names.extend(STATIC_TESTS.iter().map(|s| s.to_string()));
    programs.extend(cbuild::build_named(&toolchain, &libc, STATIC_TESTS)?);
    programs.push(("c-rust-std".to_string(), cbuild::build_rust_std(&toolchain, &libc)?));
    programs.push(cbuild::build_sqlite(&toolchain, &libc)?);
    // libpng comes from the Firefox source tree and links the zlib port, so
    // this row also proves two third-party libraries coexist in one process.
    programs.push(crate::cports::build_libpng(&toolchain, &libc)?);
    let dynamic = cbuild::build_dynamic(&toolchain, &libc)?;
    programs.extend(dynamic.programs.iter().cloned());

    let mut resources: Vec<(String, Vec<u8>)> = Vec::new();
    for (soname, path) in &dynamic.libs {
        resources.push((format!("/lib/{soname}"), std::fs::read(path)?));
    }
    let plug = dynamic.libs.iter().find(|(n, _)| n == "libplug.so").ok_or("libplug.so was not built")?;
    for (name, bytes) in hostile_libraries(&std::fs::read(&plug.1)?)? {
        resources.push((format!("/lib/{name}"), bytes));
    }
    // A perfectly valid library in a writable directory: it must still be refused.
    resources.push(("/tmp/libplug.so".into(), std::fs::read(&plug.1)?));

    // The runtime suite boots with a larger guest (1 GiB by default), so the
    // 128 MiB Limine payload ceiling does not apply to this image. The base OS
    // image remains under the limit and is checked by its own gates.
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let expected = expected_checks()?;
    println!("firefox-runtime suite: {} MiB guest, {} test programs, {} checks", opts.memory_mib, programs.len() - 1, expected.len());
    let image = crate::build_image_with_resources(
        opts.release,
        &[],
        None,
        &programs,
        &["c-rt-runner".to_string()],
        Some("stoatos-firefox-runtime.img"),
        &resources,
    )?;

    let evidence = evidence_dir();
    std::fs::create_dir_all(&evidence)?;
    let data = evidence.join("data.img");
    let _ = std::fs::remove_file(&data);
    crate::image::ensure_data_image_mib(&data, opts.data_mib)?;
    let serial = evidence.join("serial.log");
    let _ = std::fs::remove_file(&serial);
    println!("booting the guest ({} MiB, {})...", opts.memory_mib, if opts.tcg { "TCG" } else { "auto accelerator" });
    let config = qemu::Config {
        network: true,
        image,
        data_image: data,
        memory_mib: opts.memory_mib,
        headless: true,
        accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.clone()),
        qmp_stdio: true,
        absolute_pointer: true,
    };
    let mut child = qemu::command(&config)?.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;
    let mut qmp = qemu::Qmp::from_child(&mut child)?;
    let finished = wait_for(&mut child, &serial, "rt: DONE", Duration::from_secs(1800));
    std::thread::sleep(Duration::from_millis(300));
    let log = read_log(&serial);
    qmp.quit();
    let _ = child.wait();

    let lines: Vec<&str> = log.lines().filter_map(|l| l.find("rt: ").map(|at| &l[at..])).collect();
    let mut report = Report { rows: Vec::new() };
    report.check("guest suite completed", finished.is_ok(), finished.err().map(|e| e.to_string()).unwrap_or_default());
    for name in &expected {
        let pass = lines.iter().any(|l| *l == format!("rt: PASS {name}"));
        let fail = lines.iter().find(|l| l.starts_with(&format!("rt: FAIL {name}")));
        report.check(
            name,
            pass && fail.is_none(),
            fail.map(|l| l.to_string()).unwrap_or_else(|| if pass { String::new() } else { "no PASS line from the guest".into() }),
        );
    }
    let bad: Vec<&&str> = lines.iter().filter(|l| l.starts_with("rt: FAIL") || l.starts_with("rt: PROGRAM-FAIL")).collect();
    report.check("no failed guest checks or programs", bad.is_empty(), format!("{bad:?}"));
    report.check(
        "guest summary reports zero failed programs",
        lines.iter().any(|l| l.starts_with("rt: SUMMARY") && l.ends_with("programs_failed=0")),
        "",
    );
    report.check("no kernel exception or panic", !log.contains("KERNEL EXCEPTION") && !log.contains("KERNEL PANIC"), "");

    std::fs::write(evidence.join("guest-lines.txt"), lines.join("\n") + "\n")?;
    let failures = report.failures();
    let verdict = format!(
        "StoatOS firefox-runtime suite: {}\nchecks={} failures={}\nmemory={} MiB\nserial={}\n",
        if failures == 0 { "PASS" } else { "FAIL" },
        report.rows.len(),
        failures,
        opts.memory_mib,
        serial.display()
    );
    std::fs::write(evidence.join("result.txt"), &verdict)?;
    println!("{verdict}");
    if failures > 0 {
        for (name, _, detail) in report.rows.iter().filter(|row| !row.1) {
            println!("  FAILED {name}: {detail}");
        }
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let kept = util::build_dir().join(format!("firefox-runtime-failed-{stamp}"));
        if std::fs::create_dir_all(&kept).is_ok() {
            for name in ["serial.log", "result.txt", "guest-lines.txt"] {
                let _ = std::fs::copy(evidence.join(name), kept.join(name));
            }
            println!("  failing run's evidence kept in {}", kept.display());
        }
        return err(format!("{failures} firefox-runtime check(s) failed; evidence in {}", evidence.display()));
    }
    Ok(())
}
