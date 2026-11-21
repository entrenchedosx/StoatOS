//! `cargo xtask yara`: the genuine upstream YARA engine as a TigerOS package.
//!
//! The sources in `userland/ports/yara` are unmodified YARA 4.5.4 (BSD-3-Clause):
//! `libyara` (rule compiler, lexer/parser, string and hex atoms, Aho-Corasick,
//! regex VM, execution engine, file mapping, scanning) plus the upstream `yara`
//! command-line scanner. Two build-time selections are made, exactly as YARA's
//! own build system makes them:
//!
//! * `libyara/modules/module_list` is empty: no optional modules (`pe`, `elf`,
//!   `hash`, `math`, `cuckoo`, `magic`, ...) are compiled. Rules that use them
//!   fail to compile with "unknown module", which is reported honestly.
//! * `USE_NO_PROC` selects upstream's `proc/none.c`: process-memory scanning is
//!   not available on this target, so no ptrace surface exists.
//!
//! Everything else is upstream code. The command builds the engine, signs it as
//! a `.tapp`, and proves in a guest that the installed tool compiles rules and
//! scans a file before and after a reboot.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::qemu::Qmp;
use crate::scenario::{find_window, parse_layout};
use crate::scenario02::focus;
use crate::smoke::{Guest, Report};
use crate::util::{self, Result};

const ID: &str = "org.tigeros.yara";
const NAME: &str = "YARA";
const VERSION: &str = "4.5.4";
const PACKAGES: &str = "/usr/share/packages";
const RULES: &str = "/usr/share/security/demo.yar";
const BAD_RULES: &str = "/usr/share/security/bad.yar";
const SAMPLE: &str = "/usr/share/security/sample.bin";
const INSTALLED: &str = "/home/tiger/Applications/org.tigeros.yara/bin/yara";

fn source_dir() -> PathBuf {
    util::repo_root().join("userland/ports/yara")
}

fn c_sources(directory: &Path) -> Result<Vec<PathBuf>> {
    let mut sources = Vec::new();
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        if path.extension().and_then(|extension| extension.to_str()) == Some("c") {
            sources.push(path);
        }
    }
    Ok(sources)
}

fn abi() -> (u32, u32) {
    (tiger_protocol::abi::ABI_MAJOR, tiger_protocol::abi::ABI_MINOR)
}

/// Upstream's build-time choices for this target, expressed as preprocessor
/// definitions. They select code paths YARA itself ships for such platforms.
fn defines() -> Vec<String> {
    ["_GNU_SOURCE=1", "USE_NO_PROC=1", "HAVE_STDBOOL_H=1", "HAVE_STRLCPY=1", "HAVE_STRLCAT=1", "HAVE_MEMMEM=1"]
        .iter()
        .map(|value| value.to_string())
        .collect()
}

/// Compiles every libyara translation unit, the no-process backend and the
/// upstream CLI (excluding `yarac`, whose `main` would collide).
pub fn build_elf() -> Result<PathBuf> {
    let toolchain = crate::cbuild::Toolchain::find()?;
    let libc = crate::cbuild::build_libc(&toolchain)?;
    let source = source_dir();
    let objects_dir = util::build_dir().join("yara").join("obj");
    std::fs::create_dir_all(&objects_dir)?;
    let include_dirs = vec![source.join("libyara/include"), source.join("libyara"), source.join("cli")];
    let defines = defines();
    let mut sources: Vec<PathBuf> = c_sources(&source.join("libyara"))?;
    sources.sort();
    sources.push(source.join("libyara/proc/none.c"));
    let mut cli: Vec<PathBuf> = c_sources(&source.join("cli"))?;
    cli.sort();
    for path in cli {
        if path.file_name().and_then(|name| name.to_str()) != Some("yarac.c") {
            sources.push(path);
        }
    }

    let mut objects = Vec::new();
    let mut names = std::collections::HashSet::new();
    for file in &sources {
        let stem = file.file_stem().and_then(|stem| stem.to_str()).ok_or("non-UTF-8 YARA source name")?;
        let prefix = if file.starts_with(source.join("cli")) { "cli-" } else { "lib-" };
        let mut object_name = format!("{prefix}{stem}.o");
        // libyara and the CLI both have a `threading.c`; keep their objects apart.
        if !names.insert(object_name.clone()) {
            object_name = format!("{prefix}{stem}-{}.o", names.len());
            names.insert(object_name.clone());
        }
        let object = objects_dir.join(object_name);
        crate::cbuild::compile(
            &toolchain,
            &crate::cbuild::Compile { source: file, object: &object, include_dirs: &include_dirs, defines: &defines, strict: false },
        )?;
        objects.push(object);
    }
    // The loader's maximum stack; the engine recurses through nested rule
    // expressions and the regex VM, and deep rules are refused by YARA's own
    // nesting limits before they can exhaust this.
    crate::cbuild::link(&toolchain, &libc, &crate::cbuild::LinkSpec { name: "yara", objects: &objects, stack_kib: 512 })
}

/// The controlled, non-malicious fixture the guest scans, plus the rule sets.
pub fn sample_bytes() -> Vec<u8> {
    let mut bytes = Vec::with_capacity(128);
    bytes.extend_from_slice(b"TigerOS-YARA-TEST\0");
    bytes.extend_from_slice(b"..\x00\xff..TigerOS-HEX..\x7f..");
    bytes.extend_from_slice(b"documented non-malicious fixture for the YARA port");
    while bytes.len() < 128 {
        bytes.push(0x2e);
    }
    bytes.truncate(128);
    bytes
}

fn demo_rules() -> String {
    String::from(
        "// Controlled, non-malicious fixture for the TigerOS YARA port.\n\
         rule tiger_demo : tigeros demo\n\
         {\n\
             meta:\n\
                 author = \"TigerOS validation\"\n\
                 description = \"text and hex patterns plus a filesize condition\"\n\
             strings:\n\
                 $text = \"TigerOS-YARA-TEST\" ascii\n\
                 $hex = { 54 69 67 65 72 4F 53 2D 48 45 58 }\n\
             condition:\n\
                 $text and $hex and filesize == 128 and uint16(0) == 0x6954\n\
         }\n\
         \n\
         rule tiger_wildcard : tigeros demo\n\
         {\n\
             strings:\n\
                 $pattern = { 54 69 ?? 65 [2-4] 4F 53 }\n\
                 $nocase = \"tigeros-yara-test\" nocase\n\
             condition:\n\
                                  any of ($pattern, $nocase)
\n\
         }\n\
         \n\
         rule tiger_regex : tigeros demo
\n\
         {\n\
             strings:\n\
                 $regex = /TigerOS-[A-Z]+/
\n\
             condition:\n\
                 $regex
\n\
         }\n\
         \n\
         rule tiger_absent : tigeros demo
\n\
         {\n\
             strings:\n\
                 $never = \"MALWARE-NOT-PRESENT\"\n\
             condition:\n\
                 $never\n\
         }\n\
         \n\
         rule tiger_string_count : tigeros demo
\n\
         {\n\
             strings:\n\
                 $dash = \"-\"\n\
             condition:\n\
                 #dash == 3 and $dash at 7\n\
         }\n",
    )
}

fn bad_rules() -> String {
    String::from("rule broken {\n    strings:\n        $a = \"x\"\n    condition:\n        $a and\n}\n")
}

pub fn package(key: Option<&Path>) -> Result<PathBuf> {
    let elf = build_elf()?;
    let source = source_dir();
    let manifest = tiger_pkg::Manifest {
        id: ID.to_string(),
        name: "YARA - pattern matching".to_string(),
        version: tiger_pkg::Version::parse(VERSION).ok_or("invalid package version")?,
        description:
            "Compile YARA rules and scan files: text, hex and regex strings, rule conditions, accurate matches (upstream YARA 4.5.4)"
                .to_string(),
        publisher: "VirusTotal, ported to TigerOS".to_string(),
        exec: "bin/yara".to_string(),
        min_abi: abi(),
        capabilities: Vec::new(),
        depends: Vec::new(),
    };
    let files = vec![
        ("bin/yara".to_string(), std::fs::read(&elf)?),
        ("share/LICENSE".to_string(), std::fs::read(source.join("LICENSE"))?),
        ("share/README.md".to_string(), std::fs::read(source.join("README.md"))?),
        // A controlled, non-malicious example the installed tool can be run on
        // without the user having to write a rule first.
        ("share/example.yar".to_string(), demo_rules().into_bytes()),
        ("share/example.bin".to_string(), sample_bytes()),
    ];
    let unsigned = tiger_pkg::build(&manifest, &files).map_err(|error| format!("cannot build the YARA package: {error}"))?;
    let signed = match key {
        Some(path) => crate::trust::sign_with(&unsigned, &crate::trust::load_key(path)?)?,
        None => crate::trust::sign(&unsigned)?,
    };
    let parsed = tiger_pkg::parse(&signed, abi()).map_err(|error| format!("the YARA package fails validation: {error}"))?;
    let out = util::build_dir().join("security");
    std::fs::create_dir_all(&out)?;
    let path = out.join(format!("{ID}-{VERSION}.tapp"));
    std::fs::write(&path, &signed)?;
    println!(
        "security tool: {NAME} {VERSION} - ELF {} KiB, package {} KiB, id {ID}, exec bin/yara, no privileges, sha256 {}",
        std::fs::metadata(&elf)?.len() / 1024,
        signed.len() / 1024,
        &tiger_pkg::hex(&parsed.digest)[..16]
    );
    println!("package: {}", path.display());
    Ok(path)
}

pub fn command(opts: &crate::Options) -> Result<()> {
    let package = package(opts.package_key.as_deref())?;
    if opts.nss_build_only {
        return Ok(());
    }
    run(package, opts.release, opts.tcg, opts.memory_mib.unwrap_or(512))
}

fn type_command(d: &mut crate::scenario::Driver<'_>, terminal: u32, line: &str, label: &str, expected: &str) -> Result<bool> {
    focus(d, terminal)?;
    let mark = d.mark();
    d.type_line(line)?;
    Ok(d.expect(label, mark, expected))
}

fn run(package: PathBuf, release: bool, tcg: bool, memory_mib: u32) -> Result<()> {
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let _lock = util::ValidationLock::acquire()?;
    let file = package.file_name().ok_or("bad package path")?.to_string_lossy().into_owned();
    let resources = vec![
        (format!("{PACKAGES}/{file}"), std::fs::read(&package)?),
        (RULES.to_string(), demo_rules().into_bytes()),
        (BAD_RULES.to_string(), bad_rules().into_bytes()),
        (SAMPLE.to_string(), sample_bytes()),
        crate::trust::resource(),
    ];
    let image = crate::build_image_with_resources(release, &[], None, &[], &[], Some("tigeros-yara.img"), &resources)?;
    let evidence = util::build_dir().join("validation").join("yara");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, 128)?;
    let mut report = Report { rows: Vec::new() };

    println!("boot 1: install YARA and scan the fixture...");
    let mut guest = crate::smoke::boot_guest(image.clone(), data.clone(), evidence.join("serial1.log"), memory_mib, tcg, false)?;
    let outcome = first_boot(&mut guest, &evidence.join("screenshots"), &mut report);
    if let Err(error) = &outcome {
        report.check("boot 1 scenario completed", false, error.to_string());
    }
    if outcome.is_ok() {
        let _ = guest.child.wait();
    } else {
        let _ = guest.child.kill();
    }
    drop(guest);

    if outcome.is_ok() {
        println!("boot 2: run the installed engine again after a power cycle...");
        let mut guest = crate::smoke::boot_guest(image, data, evidence.join("serial2.log"), memory_mib, tcg, false)?;
        let outcome = second_boot(&mut guest, &evidence.join("screenshots"), &mut report);
        if let Err(error) = &outcome {
            report.check("boot 2 scenario completed", false, error.to_string());
        }
        let _ = guest.child.kill();
    }
    println!("\n{} checks, {} failed", report.rows.len(), report.failures());
    println!("evidence: {}", evidence.display());
    if report.failures() > 0 { util::err("the YARA scenario failed") } else { Ok(()) }
}

fn first_boot(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = crate::scenario::Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    std::thread::sleep(Duration::from_millis(1500));

    type_command(
        &mut d,
        terminal,
        &format!("install {PACKAGES}/org.tigeros.yara-4.5.4.tapp"),
        "the YARA package installs from a trusted signature",
        "signed by TigerOS Test Publisher",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("run {INSTALLED} {RULES} {SAMPLE}"),
        "the installed upstream engine compiles rules and reports a match",
        "tiger_demo",
    )?;
    let log = d.guest.log();
    d.report.check("the text+hex+filesize rule matched the fixture", log.contains("tiger_demo ") || log.contains("tiger_demo /"), "");
    d.report.check("the non-matching rule did not fire", !log.contains("tiger_absent ") && !log.contains("tiger_absent /"), "");
    type_command(&mut d, terminal, &format!("run {INSTALLED} -s {RULES} {SAMPLE}"), "matched strings are printed with offsets", "0x0:")?;
    type_command(
        &mut d,
        terminal,
        &format!("run {INSTALLED} {BAD_RULES} {SAMPLE}"),
        "a malformed rule is rejected with a compiler diagnostic",
        "error: rule",
    )?;
    d.guest.wait_for("yara status=1", Duration::from_secs(20))?;
    d.report.check("the rejected rule exits with a failure status", d.guest.log().contains("yara status=1"), "");
    type_command(&mut d, terminal, "shutdown", "the guest powers off cleanly", "powering off")?;
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while d.guest.child.try_wait()?.is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(300));
    }
    let log = d.guest.log();
    d.report.check("no kernel panic or exception during the run", !log.contains("KERNEL PANIC") && !log.contains("EXCEPTION"), "");
    Ok(())
}

fn second_boot(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = crate::scenario::Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    std::thread::sleep(Duration::from_millis(1500));

    type_command(&mut d, terminal, "apps", "after a reboot YARA is still installed", "apps: 1 installed, 0 incomplete")?;
    type_command(
        &mut d,
        terminal,
        &format!("run {INSTALLED} {RULES} {SAMPLE}"),
        "the installed engine scans again without reinstalling",
        "tiger_demo",
    )?;
    type_command(&mut d, terminal, "uninstall org.tigeros.yara", "the engine uninstalls cleanly", "uninstalled org.tigeros.yara")?;
    type_command(&mut d, terminal, "apps", "the registry is empty again", "apps: 0 installed, 0 incomplete")?;
    Ok(())
}
