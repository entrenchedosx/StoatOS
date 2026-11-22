//! `cargo xtask tigerwin`: real Windows x64 PE32+ acceptance.
//!
//! The fixtures in `userland/tests/tigerwin` are authentic MinGW-w64 PE32+
//! images. They are copied into a clearly labelled 512 MiB QEMU fixture at
//! `/opt/tigerwin`, then executed by the native `/bin/tigerwin.elf` through
//! Tiger Terminal. The checks read the kernel's serial log; none of the PE
//! output is synthesized by the host.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::image;
use crate::qemu::Qmp;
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
    ("dlltest.exe", "1a004eae1c70bf564f20b139ebef08258aac6f1a95b14b46841261c78ecf9fd1"),
    ("missing.exe", "7e2f2d7eb9e11118de27fc35b536f1798cb54596835398a3a569960fe659dfc3"),
    ("bad.exe", "cf7faa766959aa7ac70ce27c253eed8afa297505b56f07765d6df38d1d087e99"),
    ("bad-wx.exe", "59fb00081bf14c663069fa1ad315e1e3a4f7277fc768cae0f3abafe60df578b7"),
    ("bad-overlap.exe", "1c6226a22c48bdeb6e2834f2fb1c47e98797c63540505ead84c97fbf306437eb"),
    ("bad-import.exe", "814db98ef3c029fbaa8bc4024eba71d6aaaf09d123de3d7e40ff87abb510da70"),
    ("bad-reloc.exe", "93cd70ef9db44dd2c153adf9a9c4928611a136af80193e90c797d247aded9c1f"),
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
    qmp.quit();
    let _ = guest.child.wait();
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
