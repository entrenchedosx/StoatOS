//! `cargo xtask tigerwin`: real Windows x64 PE32+ acceptance.
//!
//! The fixtures in `userland/tests/tigerwin` are authentic MinGW-w64 PE32+
//! images. They are copied into a clearly labelled 512 MiB QEMU fixture at
//! `/opt/tigerwin`, then executed by the native `/bin/tigerwin.elf` through
//! Terminal. The checks read the kernel's serial log; none of the PE
//! output is synthesized by the host.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::image;
use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout};
use crate::smoke::{self, Guest, Report};
use crate::util::{self, Result, err};

pub struct Options {
    pub release: bool,
    pub tcg: bool,
    pub memory_mib: u32,
}

const FIXTURES: &[(&str, &str)] = &[
    ("hello.exe", "74a57acf936883fd194d273ee6cf41bf7237ee222be71a85fc8ea1d07f293ae5"),
    ("args.exe", "2b87e406dd4513dbd67816c8d6a0397f41b7fb5652d5852d6674c4bf39495cc4"),
    ("file.exe", "a40d2d13c4a9985ea4657650af2e46dc091dd6db6799d66f3f5920001897d899"),
    ("reloc.exe", "ff5dbe99590e954a5f2bc1fecc651a07edf761dfd32a86e7f11838095d8ac0a1"),
    ("crash.exe", "b6f67177ba4057eb40cc4ec8786b946085aa8bfe4252d8ded894b284e7608015"),
    ("helper.dll", "274c44a47b23e928cc363da39c158a0b82e2ba62ebc05c963e04230b84ab2d1a"),
    ("dlltest.exe", "34fb4214a589540c73e20fded1131c8d74c9533ad0b81421ecbb322a1a665788"),
    ("invalid.exe", "1f570f3f5ba7277bc46df7d95d8bf2c6b911092b669c75b2260585b58a013cbc"),
    ("forward.dll", "fda55b1703b79f9bde1545cc61e1f4b80bf1f92dca6e776c05aa2d6942541d84"),
    ("forwardtest.exe", "ded01475184d827f15a8dfa87913a140b79dc4abd8639e8f2594b590b260bed6"),
    ("registry.exe", "bf6bbf61e6115872cda1768a37b768d5f196f3b7ce08c685bb619462163e7cd9"),
    ("notepad-x64.exe", "7f2ebe9a4daa3817690a0f83a3980a4fd5d831674d7246630b68f9c93c9cda5d"),
    ("missing.exe", "7e2f2d7eb9e11118de27fc35b536f1798cb54596835398a3a569960fe659dfc3"),
    ("bad.exe", "cf7faa766959aa7ac70ce27c253eed8afa297505b56f07765d6df38d1d087e99"),
    ("bad-wx.exe", "59fb00081bf14c663069fa1ad315e1e3a4f7277fc768cae0f3abafe60df578b7"),
    ("bad-overlap.exe", "1c6226a22c48bdeb6e2834f2fb1c47e98797c63540505ead84c97fbf306437eb"),
    ("bad-import.exe", "814db98ef3c029fbaa8bc4024eba71d6aaaf09d123de3d7e40ff87abb510da70"),
    ("bad-reloc.exe", "93cd70ef9db44dd2c153adf9a9c4928611a136af80193e90c797d247aded9c1f"),
    ("gui.exe", "30363237488ce06d9ddebad06526fb1fedb69d5305ad4dd59d33df381601f5a3"),
    ("tls.exe", "dc7c283e2847a80b98fbfc11ee9bd70b72ebc3c2b50c5da1dc85f188662e2d42"),
    ("threadtls.exe", "a24a504c80ca97d2b719a11c0bd864ba0028a8ad8e847bc7e5ba727254c947c7"),
];

fn evidence_dir() -> PathBuf {
    util::build_dir().join("tigerwin")
}

fn fixtures() -> Result<Vec<(String, Vec<u8>)>> {
    let root = util::repo_root().join("userland/tests/tigerwin");
    let mut resources = Vec::new();
    for (name, expected) in FIXTURES {
        let bytes = std::fs::read(root.join(name))?;
        let actual = util::sha256_hex(&bytes);
        if actual != *expected {
            return err(format!("fixture {name} has SHA-256 {actual}, expected {expected}"));
        }
        resources.push((format!("/opt/tigerwin/{name}"), bytes));
    }
    Ok(resources)
}

/// Types a complete command into the focused Terminal and returns the serial
/// offset at which its output begins.
fn command(guest: &mut Guest, qmp: &mut Qmp, text: &str) -> Result<usize> {
    let mark = guest.log().len();
    qmp.type_text(text)?;
    qmp.send_key(&["ret"], 20)?;
    Ok(mark)
}

fn expect(guest: &mut Guest, report: &mut Report, label: &str, mark: usize, needle: &str, timeout: Duration) {
    match guest.wait_after(mark, needle, timeout) {
        Ok(_) => report.check(label, true, ""),
        Err(error) => report.check(label, false, error.to_string()),
    }
}

fn run_expect(
    guest: &mut Guest,
    qmp: &mut Qmp,
    report: &mut Report,
    label: &str,
    text: &str,
    output: &str,
    status: &str,
) -> Result<()> {
    let mark = command(guest, qmp, text)?;
    expect(guest, report, &format!("{label}: Windows output"), mark, output, Duration::from_secs(45));
    expect(guest, report, &format!("{label}: exit status"), mark, status, Duration::from_secs(45));
    Ok(())
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    // The PE runtime and authentic Windows images push the validation initramfs
    // just past the 128 MiB product budget. This fixture boots at 512 MiB and
    // is labelled as a large-payload test, not as product-boot evidence.
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    // The fixture adds the PE runtime and about 50 KiB of authentic Windows
    // images. It is a labelled 512 MiB test boot, not a claim about the 128 MiB
    // Desktop product image.
    let toolchain = crate::cbuild::Toolchain::find()?;
    let libc = crate::cbuild::build_libc(&toolchain)?;
    let tigerwin = crate::cbuild::build_named(&toolchain, &libc, &["tigerwin"])?
        .into_iter()
        .next()
        .ok_or("tigerwin runtime was not built")?;
    // Keep the compatibility runtime out of the constrained product initramfs;
    // this fixture installs it as an extra application under its final name.
    let extra_apps = vec![(String::from("tigerwin"), tigerwin.1)];
    let resources = fixtures()?;
    let image = crate::build_image_with_resources(
        opts.release,
        &[],
        None,
        &extra_apps,
        &[],
        Some("tigeros-tigerwin.img"),
        &resources,
    )?;
    let evidence = evidence_dir();
    std::fs::create_dir_all(&evidence)?;
    let data = evidence.join("data.img");
    // This is a test disk. It must start empty so the file fixture writes a
    // fresh file and no previous run can satisfy its read.
    let _ = std::fs::remove_file(&data);
    image::ensure_data_image_mib(&data, 64)?;
    let serial = evidence.join("serial.log");

    let mut report = Report { rows: Vec::new() };
    println!("TigerWin fixture: {} MiB, TCG={}, image={}", opts.memory_mib, opts.tcg, image.display());
    let mut guest = match smoke::boot_guest(image.clone(), data, serial.clone(), opts.memory_mib, opts.tcg, true) {
        Ok(guest) => guest,
        Err(error) => {
            report.check("QEMU fixture starts", false, error.to_string());
            return finish(&evidence, &report);
        }
    };
    if let Err(error) = guest.wait_for("desktop ready", Duration::from_secs(240)) {
        report.check("TigerOS desktop reaches ready state", false, error.to_string());
        return finish(&evidence, &report);
    }
    report.check("TigerOS desktop reaches ready state", true, "");
    let mut qmp = match Qmp::from_child(&mut guest.child) {
        Ok(qmp) => qmp,
        Err(error) => {
            report.check("QMP control channel opens", false, error.to_string());
            return finish(&evidence, &report);
        }
    };

    // 1. The first real PE: genuine imports, genuine x64 entry and ExitProcess(0).
    run_expect(
        &mut guest,
        &mut qmp,
        &mut report,
        "hello.exe",
        "tigerwin /opt/tigerwin/hello.exe",
        "terminal: output: Hello from Windows EXE on TigerOS",
        "terminal: ran 1 program(s): exit status 0",
    )?;

    // 2. UTF-16 arguments, GetCommandLineW and the environment.
    let mark = command(&mut guest, &mut qmp, "export TIGERWIN_TEST=TigerWinEnv")?;
    expect(&mut guest, &mut report, "environment is exported in TigerOS", mark, "terminal: exec: export", Duration::from_secs(20));
    run_expect(
        &mut guest,
        &mut qmp,
        &mut report,
        "args.exe",
        "tigerwin /opt/tigerwin/args.exe one \"two words\"",
        "terminal: output: argc=3 argv1=one argv2=two words env=TigerWinEnv",
        "terminal: ran 1 program(s): exit status 7",
    )?;

    // 3. CreateFileW/WriteFile/ReadFile, heap and VirtualAlloc.
    run_expect(
        &mut guest,
        &mut qmp,
        &mut report,
        "file.exe",
        "tigerwin /opt/tigerwin/file.exe",
        "terminal: output: file: read/write/heap/virtual ok",
        "terminal: ran 1 program(s): exit status 0",
    )?;

    // 4. A real PE DLL, its export table and DllMain initialization.
    run_expect(
        &mut guest,
        &mut qmp,
        &mut report,
        "dlltest.exe",
        "tigerwin /opt/tigerwin/dlltest.exe",
        "terminal: output: dll sum=42 name=TigerWin helper.dll",
        "terminal: ran 1 program(s): exit status 0",
    )?;

    // 4b. Typed handles are not TigerOS file descriptors. A bogus Windows
    // HANDLE and HMODULE must produce Win32 failure and the matching error.
    run_expect(
        &mut guest,
        &mut qmp,
        &mut report,
        "invalid handles",
        "tigerwin /opt/tigerwin/invalid.exe",
        "terminal: output: invalid: invalid handles and modules rejected",
        "terminal: ran 1 program(s): exit status 0",
    )?;

    // 5. A forwarded DLL export resolves through helper.dll loaded from the
    // Windows image's directory, rather than being rejected.
    run_expect(
        &mut guest,
        &mut qmp,
        &mut report,
        "forwarded export",
        "tigerwin /opt/tigerwin/forwardtest.exe",
        "terminal: output: forward sum=42",
        "terminal: ran 1 program(s): exit status 0",
    )?;

    // 5. A non-preferred image base forces base relocations before execution.
    run_expect(
        &mut guest,
        &mut qmp,
        &mut report,
        "reloc.exe",
        "tigerwin --image-base=0x150000000 /opt/tigerwin/reloc.exe",
        "terminal: output: relocation survived",
        "terminal: ran 1 program(s): exit status 0",
    )?;

    // 5a. A genuine TLS directory: callbacks fire before entry with the
    // template value, GS:[0x30]/GS:[0x58] resolve to a real TEB and TLS array,
    // &tls_value is inside the allocated block, and mutations persist across
    // noinline reads. The fixture exits 0 only if every check held.
    run_expect(
        &mut guest,
        &mut qmp,
        &mut report,
        "PE TLS callbacks and GS-relative thread-local data",
        "tigerwin /opt/tigerwin/tls.exe",
        "terminal: output: tls: cb=1 reason=1 template=1234 initial=1234 slot=1234 addr=1 first=4321 second=99 gs=1",
        "terminal: ran 1 program(s): exit status 0",
    )?;

    // 5b. Two real Windows threads each get a private TEB, TLS array and copy
    // of the non-zero template. Their GS-relative writes are independent, the
    // main thread's value survives, and DLL_THREAD_ATTACH/DETACH fire once per
    // worker while the main thread keeps its DLL_PROCESS_ATTACH state.
    run_expect(
        &mut guest,
        &mut qmp,
        &mut report,
        "per-thread TLS and thread callbacks",
        "tigerwin /opt/tigerwin/threadtls.exe",
        "terminal: output: threads: created=1 started=2 passed=2 attach=2 detach=2 proc=1 main=4369 t1=8192 t2=8193 ids=1 teb=1 proc_detach=1",
        "terminal: ran 1 program(s): exit status 0",
    )?;

    // 5c. A user-scoped registry key is persisted by the compatibility layer,
    // not by a native TigerOS configuration file exposed as a Windows key.
    run_expect(
        &mut guest,
        &mut qmp,
        &mut report,
        "registry writes a user value",
        "tigerwin /opt/tigerwin/registry.exe",
        "terminal: output: registry: wrote hello",
        "terminal: ran 1 program(s): exit status 0",
    )?;
    run_expect(
        &mut guest,
        &mut qmp,
        &mut report,
        "registry read-back across Windows processes",
        "tigerwin /opt/tigerwin/registry.exe",
        "terminal: output: registry: read hello via open",
        "terminal: ran 1 program(s): exit status 0",
    )?;

    // 6. Malformed image and unresolved import diagnostics.
    let mark = command(&mut guest, &mut qmp, "tigerwin /opt/tigerwin/bad.exe")?;
    expect(
        &mut guest,
        &mut report,
        "malformed PE is rejected with a diagnostic",
        mark,
        "terminal: output: tigerwin: /opt/tigerwin/bad.exe:",
        Duration::from_secs(30),
    );
    expect(
        &mut guest,
        &mut report,
        "malformed PE exits nonzero",
        mark,
        "terminal: ran 1 program(s): exit status 127",
        Duration::from_secs(30),
    );
    for (name, diagnostic) in [
        ("bad-wx.exe", "requests writable executable memory"),
        ("bad-overlap.exe", "overlaps the headers or another section"),
        ("bad-import.exe", "invalid import descriptor"),
        ("bad-reloc.exe", "unsupported relocation type 15"),
    ] {
        let mark = command(&mut guest, &mut qmp, &format!("tigerwin /opt/tigerwin/{name}"))?;
        expect(
            &mut guest,
            &mut report,
            &format!("{name} is rejected"),
            mark,
            diagnostic,
            Duration::from_secs(30),
        );
    }
    let mark = command(&mut guest, &mut qmp, "tigerwin /opt/tigerwin/missing.exe")?;
    expect(
        &mut guest,
        &mut report,
        "missing DLL is reported by name",
        mark,
        "tigerwin: /opt/tigerwin/missing.exe: missing DLL absent.dll",
        Duration::from_secs(30),
    );

    // 8b. A real, independently developed MIT-licensed x64 GUI image. Its
    // import table is parsed in full; Phase 40 stops at the first unsupported
    // system DLL instead of pretending the application is compatible.
    let mark = command(&mut guest, &mut qmp, "tigerwin /opt/tigerwin/notepad-x64.exe")?;
    expect(
        &mut guest,
        &mut report,
        "third-party GUI image is parsed and its missing API is reported",
        mark,
        "tigerwin: /opt/tigerwin/notepad-x64.exe: unresolved import KERNEL32.dll!MulDiv",
        Duration::from_secs(30),
    );

    // 7. A PE page fault must terminate only the Windows process.
    let mark = command(&mut guest, &mut qmp, "tigerwin /opt/tigerwin/crash.exe")?;
    expect(
        &mut guest,
        &mut report,
        "crashing PE prints before its fault",
        mark,
        "terminal: output: crash before fault",
        Duration::from_secs(30),
    );
    expect(
        &mut guest,
        &mut report,
        "PE page fault is contained in the TigerWin process",
        mark,
        "exit status 142 (crashed: page fault)",
        Duration::from_secs(30),
    );
    let mark = command(&mut guest, &mut qmp, "echo tigerwin-survived")?;
    expect(
        &mut guest,
        &mut report,
        "desktop survives the contained PE fault",
        mark,
        "terminal: exec: echo tigerwin-survived",
        Duration::from_secs(20),
    );

    // 8. Two independent Windows process launches and the ordinary native ELF
    // path in the same Terminal.
    for attempt in 1..=2 {
        run_expect(
            &mut guest,
            &mut qmp,
            &mut report,
            &format!("separate Windows process {attempt}"),
            "tigerwin /opt/tigerwin/hello.exe",
            "terminal: output: Hello from Windows EXE on TigerOS",
            "terminal: ran 1 program(s): exit status 0",
        )?;
    }
    run_expect(
        &mut guest,
        &mut qmp,
        &mut report,
        "native ELF regression",
        "hello",
        "terminal: output: Hello from C on TigerOS! argc=1",
        "terminal: ran 1 program(s): exit status 0",
    )?;
    // The Terminal's `.exe` association routes an explicitly named Windows
    // image through TigerWin without the user typing the runtime name.
    run_expect(
        &mut guest,
        &mut qmp,
        &mut report,
        "explicit .exe association",
        "/opt/tigerwin/hello.exe",
        "terminal: output: Hello from Windows EXE on TigerOS",
        "terminal: ran 1 program(s): exit status 0",
    )?;

    // 9. A genuine GUI-subsystem PE32+ image. The window is created by the PE's
    // own USER32 calls and painted by its GDI calls; QMP supplies real input.
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let mark = command(&mut guest, &mut qmp, "tigerwin /opt/tigerwin/gui.exe")?;
    let opened = guest.wait_after(mark, "wm: open window", Duration::from_secs(30));
    report.check(
        "the Windows GUI image creates a TigerGlass window",
        opened.is_ok(),
        opened.err().map(|error| error.to_string()).unwrap_or_default(),
    );
    let window_id = find_window(&guest.log(), "TigerWin GUI");
    report.check(
        "the window carries the title requested by CreateWindowExW",
        window_id.is_some(),
        format!("window id: {window_id:?}"),
    );
    if let Some(window_id) = window_id {
        let layout = parse_layout(&guest.log())?;
        let mut d = Driver {
            guest: &mut guest,
            qmp,
            layout,
            shots: evidence.join("screenshots"),
            report: &mut report,
        };
        std::thread::sleep(Duration::from_millis(700));
        let painted = d.shot("p10-win32-gui-initial")?;
        let (x, y, _, _) = d.frame(window_id)?;
        let client_y = y + d.layout.title_h;
        d.click_at((x + 120, client_y + 150))?;
        std::thread::sleep(Duration::from_millis(600));
        let clicked = d.shot("p10-win32-gui-click")?;
        let changed = painted.diff_pixels(&clicked);
        d.report.check(
            "a real left click changes the PE's GDI output",
            changed > 200,
            format!("{changed} pixels changed"),
        );
        d.click_at((x + 120, client_y + 150))?;
        d.qmp.type_text(" ")?;
        std::thread::sleep(Duration::from_millis(600));
        let keyed = d.shot("p10-win32-gui-key")?;
        let key_changed = clicked.diff_pixels(&keyed);
        d.report.check(
            "a real space keypress changes the PE's GDI output",
            key_changed > 50,
            format!("{key_changed} pixels changed"),
        );
        let close = d.title_button(window_id, 0)?;
        d.click_at(close)?;
        let exited = d.guest.wait_after(mark, "terminal: ran 1 program(s): exit status 0", Duration::from_secs(30));
        d.report.check(
            "WM_CLOSE destroys the window and the PE exits cleanly",
            exited.is_ok(),
            exited.err().map(|error| error.to_string()).unwrap_or_default(),
        );
        d.qmp.quit();
        let _ = d.guest.child.wait();
    } else {
        qmp.quit();
        let _ = guest.child.wait();
    }

    let log = guest.log();
    report.check(
        "no kernel exception or panic during PE execution",
        !log.contains("KERNEL EXCEPTION") && !log.contains("KERNEL PANIC"),
        "",
    );
    report.check(
        "Windows and native processes ran in separate Terminal jobs",
        log.matches("terminal: foreground program started: tigerwin").count() >= 8,
        format!("{} TigerWin launches", log.matches("terminal: foreground program started: tigerwin").count()),
    );
    std::fs::write(evidence.join("serial.log"), &log)?;
    finish(&evidence, &report)
}

fn finish(evidence: &Path, report: &Report) -> Result<()> {
    let failures = report.failures();
    let verdict = format!(
        "TigerWin Windows x64 PE execution: {}\nchecks={} failures={}\nserial={}\n",
        if failures == 0 { "PASS" } else { "FAIL" },
        report.rows.len(),
        failures,
        evidence.join("serial.log").display()
    );
    std::fs::write(evidence.join("result.txt"), &verdict)?;
    println!("{verdict}");
    if failures > 0 {
        return err(format!("{failures} TigerWin check(s) failed; evidence in {}", evidence.display()));
    }
    Ok(())
}
