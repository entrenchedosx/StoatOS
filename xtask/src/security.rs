//! `cargo xtask security`: the first genuine third-party TigerOS Security tool.
//!
//! Builds the **unmodified Fourmilab ENT sources** (`userland/ports/ent`) with the
//! TigerOS C toolchain, links a static TigerOS ELF, packages and signs it as a
//! `.tapp`, and then proves the real binary runs in a guest: install from the
//! package, run it on a known file, power off, boot the installed system again,
//! run the same installed file without reinstalling, and uninstall it.
//!
//! ENT is an entropy/statistical analyser used in malware triage and forensics.
//! It is not a pattern matcher, and this command does not claim YARA support;
//! the YARA audit and its blockers are recorded in `docs/SECURITY_PHASE35.md`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::qemu::Qmp;
use crate::scenario::{find_window, parse_layout};
use crate::scenario02::focus;
use crate::smoke::{Guest, Report};
use crate::util::{self, Result};

const ID: &str = "org.tigeros.ent";
const NAME: &str = "ENT";
const VERSION: &str = "1.0.0";
const PACKAGES: &str = "/usr/share/packages";
const SAMPLE: &str = "/usr/share/security/sample.bin";
const INSTALLED: &str = "/home/tiger/Applications/org.tigeros.ent/bin/ent";

fn source_dir() -> PathBuf {
    util::repo_root().join("userland/ports/ent")
}

fn abi() -> (u32, u32) {
    (tiger_protocol::abi::ABI_MAJOR, tiger_protocol::abi::ABI_MINOR)
}

/// The four upstream translation units, compiled and linked for TigerOS.
pub fn build_elf() -> Result<PathBuf> {
    let toolchain = crate::cbuild::Toolchain::find()?;
    let libc = crate::cbuild::build_libc(&toolchain)?;
    let source = source_dir();
    let objects_dir = util::build_dir().join("security").join("obj");
    std::fs::create_dir_all(&objects_dir)?;
    let mut objects = Vec::new();
    for file in ["ent.c", "chisq.c", "iso8859.c", "randtest.c"] {
        let object = objects_dir.join(file.replace(".c", ".o"));
        crate::cbuild::compile(
            &toolchain,
            &crate::cbuild::Compile {
                source: &source.join(file),
                object: &object,
                include_dirs: std::slice::from_ref(&source),
                defines: &[],
                strict: false,
            },
        )?;
        objects.push(object);
    }
    crate::cbuild::link(&toolchain, &libc, &crate::cbuild::LinkSpec { name: "ent", objects: &objects, stack_kib: 64 })
}

/// One `key = value` field of a collection block.
fn field(block: &str, name: &str) -> Option<String> {
    for line in block.lines().map(str::trim) {
        let Some((key, value)) = line.split_once('=') else { continue };
        if key.trim() == name {
            return Some(value.trim().trim_matches('"').to_string());
        }
    }
    None
}

/// The collection entry for a tool, from `packages/security-collection.toml`.
/// The build refuses to package a tool the collection does not describe exactly,
/// so a profile cannot claim a version that was never built.
fn collection_entry(id: &str) -> Result<(String, String, String)> {
    let path = util::repo_root().join("packages/security-collection.toml");
    let text = std::fs::read_to_string(&path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    if !text.lines().any(|line| line.trim() == "collection = 1") {
        return Err(format!("{}: expected `collection = 1`", path.display()).into());
    }
    for block in text.split("[[package]]").skip(1) {
        if field(block, "id").as_deref() == Some(id) {
            let version = field(block, "version").ok_or_else(|| format!("{}: the {id} entry has no version", path.display()))?;
            let status = field(block, "status").unwrap_or_default();
            let category = field(block, "category").unwrap_or_default();
            return Ok((version, status, category));
        }
    }
    Err(format!("{}: no entry for {id}", path.display()).into())
}

/// Builds and signs the installable package. `key` is a publisher key on the
/// host; without one the validation publisher signs it (test images only).
pub fn package(key: Option<&Path>) -> Result<PathBuf> {
    let (collection_version, collection_status, category) = collection_entry(ID)?;
    if collection_version != VERSION || collection_status != "working" {
        return Err(
            format!("the Security collection lists {ID} {collection_version} ({collection_status}); this build is {VERSION}").into()
        );
    }
    let elf = build_elf()?;
    let source = source_dir();
    let manifest = tiger_pkg::Manifest {
        id: ID.to_string(),
        name: "ENT - entropy analysis".to_string(),
        version: tiger_pkg::Version::parse(VERSION).ok_or("invalid package version")?,
        description: "Entropy, chi-square, arithmetic mean, Monte Carlo pi and serial correlation of a file (Fourmilab ENT, public domain)"
            .to_string(),
        publisher: "Fourmilab, ported to TigerOS".to_string(),
        exec: "bin/ent".to_string(),
        min_abi: abi(),
        capabilities: Vec::new(),
        depends: Vec::new(),
    };
    // The program, its upstream documentation and the provenance record. The
    // documentation is read from the installed copy, not from the initramfs.
    let files = vec![
        ("bin/ent".to_string(), std::fs::read(&elf)?),
        ("share/ENT.html".to_string(), std::fs::read(source.join("ent.html"))?),
        ("share/PROVENANCE.md".to_string(), std::fs::read(source.join("README.md"))?),
    ];
    let unsigned = tiger_pkg::build(&manifest, &files).map_err(|error| format!("cannot build the package: {error}"))?;
    let signed = match key {
        Some(path) => crate::trust::sign_with(&unsigned, &crate::trust::load_key(path)?)?,
        // The validation key: only the images this harness builds trust it.
        None => crate::trust::sign(&unsigned)?,
    };
    let parsed = tiger_pkg::parse(&signed, abi()).map_err(|error| format!("the package fails validation: {error}"))?;
    let out = util::build_dir().join("security");
    std::fs::create_dir_all(&out)?;
    let path = out.join(format!("{ID}-{VERSION}.tapp"));
    std::fs::write(&path, &signed)?;
    println!(
        "security tool: {NAME} {VERSION} ({category}) - ELF {} KiB, package {} KiB, id {ID}, exec bin/ent, no privileges, sha256 {}",
        std::fs::metadata(&elf)?.len() / 1024,
        signed.len() / 1024,
        &tiger_pkg::hex(&parsed.digest)[..16]
    );
    println!("package: {}", path.display());
    Ok(path)
}

/// 64 KiB containing every byte value 256 times: uniform by construction, so a
/// correct analyser reports about 8.0 bits per byte and a low chi-square.
fn sample() -> Vec<u8> {
    let mut bytes = Vec::with_capacity(64 * 1024);
    for _ in 0..256 {
        for value in 0..=255u8 {
            bytes.push(value);
        }
    }
    bytes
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
    // A validation fixture: the package and the sample are carried in the image
    // on purpose, and the guest runs with more than the product's 128 MiB.
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let _lock = util::ValidationLock::acquire()?;
    let file = package.file_name().ok_or("bad package path")?.to_string_lossy().into_owned();
    let resources =
        vec![(format!("{PACKAGES}/{file}"), std::fs::read(&package)?), (SAMPLE.to_string(), sample()), crate::trust::resource()];
    let image = crate::build_image_with_resources(release, &[], None, &[], &[], Some("tigeros-security.img"), &resources)?;
    let evidence = util::build_dir().join("validation").join("security");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, 128)?;
    let mut report = Report { rows: Vec::new() };

    println!("boot 1: install ENT from a signed package and run it...");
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
        println!("boot 2: run the installed tool again after a power cycle...");
        let mut guest = crate::smoke::boot_guest(image, data, evidence.join("serial2.log"), memory_mib, tcg, false)?;
        let outcome = second_boot(&mut guest, &evidence.join("screenshots"), &mut report);
        if let Err(error) = &outcome {
            report.check("boot 2 scenario completed", false, error.to_string());
        }
        let _ = guest.child.kill();
    }
    println!("\n{} checks, {} failed", report.rows.len(), report.failures());
    println!("evidence: {}", evidence.display());
    if report.failures() > 0 { util::err("the security tool scenario failed") } else { Ok(()) }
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
        &format!("install {PACKAGES}/org.tigeros.ent-1.0.0.tapp"),
        "the ENT package installs from a trusted signature",
        "signed by TigerOS Test Publisher",
    )?;
    type_command(&mut d, terminal, "apps", "the security tool is registered", "apps: 1 installed, 0 incomplete")?;
    type_command(
        &mut d,
        terminal,
        &format!("run {INSTALLED} {SAMPLE}"),
        "the real ENT executable runs in Ring 3 and reports the entropy of the file",
        "Entropy = ",
    )?;
    // The report is several lines; wait for the last one so the checks below do
    // not race the program's output.
    d.guest.wait_for("Serial correlation coefficient is", Duration::from_secs(30))?;
    let log = d.guest.log();
    d.report.check("ENT printed its chi-square distribution", log.contains("Chi square distribution for"), "");
    d.report.check("ENT printed its Monte Carlo value for Pi", log.contains("Monte Carlo value for Pi"), "");
    d.report.check(
        "ENT's arithmetic mean and serial correlation are reported",
        log.contains("Arithmetic mean value of data bytes is 127.5000") && log.contains("Serial correlation coefficient is"),
        "",
    );
    d.report.check(
        "the report came from the installed copy, not the initramfs",
        log.contains(INSTALLED),
        log.lines().filter(|line| line.contains("ent:")).take(2).collect::<Vec<_>>().join(" | "),
    );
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

    type_command(&mut d, terminal, "apps", "after a reboot the security tool is still installed", "apps: 1 installed, 0 incomplete")?;
    type_command(
        &mut d,
        terminal,
        &format!("run {INSTALLED} {SAMPLE}"),
        "the installed tool runs again without reinstalling",
        "Entropy = ",
    )?;
    type_command(&mut d, terminal, "uninstall org.tigeros.ent", "the tool uninstalls cleanly", "uninstalled org.tigeros.ent")?;
    type_command(&mut d, terminal, "apps", "the registry is empty again", "apps: 0 installed, 0 incomplete")?;
    Ok(())
}
