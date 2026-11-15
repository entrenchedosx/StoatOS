//! `cargo xtask hardware`: boot the real TigerOS image on several QEMU machine
//! models and CPU counts, then assert that ACPI, PCI/ECAM/legacy discovery and
//! the boot-time self-tests actually ran in the guest.
//!
//! This is deliberately not a physical-hardware claim. It exercises firmware
//! variation that is available in the repository's virtual test environment;
//! physical support remains unverified until a machine is actually booted.

use std::path::Path;
use std::process::Child;
use std::time::{Duration, Instant};

use crate::qemu;
use crate::util::{self, Result, err};

pub struct Options {
    pub tcg: bool,
    pub memory_mib: u32,
    pub data_mib: u32,
}

struct Variant {
    name: &'static str,
    machine: &'static str,
    smp: &'static str,
    expected_cpus: usize,
    require_ecam: bool,
    gpt_target: bool,
    /// Use the test kernel that skips virtio-blk MSI-X, exercising a real PCI
    /// INTx line through the IOAPIC instead.
    force_intx: bool,
}

const VARIANTS: &[Variant] = &[
    Variant {
        name: "q35-smp1",
        machine: "q35,vmport=off",
        smp: "1",
        expected_cpus: 1,
        require_ecam: true,
        gpt_target: false,
        force_intx: false,
    },
    Variant {
        name: "q35-smp4",
        machine: "q35,vmport=off",
        smp: "4",
        expected_cpus: 4,
        require_ecam: true,
        gpt_target: false,
        force_intx: false,
    },
    Variant { name: "pc-smp2", machine: "pc", smp: "2", expected_cpus: 2, require_ecam: false, gpt_target: false, force_intx: false },
    Variant {
        name: "q35-gpt-target",
        machine: "q35,vmport=off",
        smp: "2",
        expected_cpus: 2,
        require_ecam: true,
        gpt_target: true,
        force_intx: false,
    },
    Variant {
        name: "q35-ioapic-intx",
        machine: "q35,vmport=off",
        smp: "1",
        expected_cpus: 1,
        require_ecam: true,
        gpt_target: false,
        force_intx: true,
    },
    Variant {
        name: "q35-ioapic-intx-smp2",
        machine: "q35,vmport=off",
        smp: "2",
        expected_cpus: 2,
        require_ecam: true,
        gpt_target: false,
        force_intx: true,
    },
    Variant {
        name: "pc-intx-fallback",
        machine: "pc",
        smp: "1",
        expected_cpus: 1,
        require_ecam: false,
        gpt_target: false,
        force_intx: true,
    },
];

fn read_log(path: &Path) -> String {
    std::fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default()
}

fn wait_for(child: &mut Child, serial: &Path, needle: &str, timeout: Duration) -> Result<String> {
    let deadline = Instant::now() + timeout;
    loop {
        let log = read_log(serial);
        if log.contains(needle) {
            return Ok(log);
        }
        if log.contains("KERNEL PANIC") || log.contains("KERNEL EXCEPTION") {
            return err(format!("guest reported a fatal error before {needle:?}"));
        }
        if let Some(status) = child.try_wait()? {
            return err(format!("QEMU exited ({status}) before {needle:?}"));
        }
        if Instant::now() >= deadline {
            let tail: Vec<&str> = log.lines().rev().take(25).collect();
            return err(format!("timed out waiting for {needle:?}; last lines (newest first): {tail:?}"));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn stop(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn acpi_cpu_count(log: &str) -> Option<usize> {
    // boot log: "ACPI rev 2 XSDT: ... N enabled CPU(s), ..."
    let line = log.lines().find(|line| line.contains("acpi: ACPI rev"))?;
    let marker = " enabled CPU(s)";
    let before = line.split(marker).next()?;
    let count = before.rsplit_once(", ")?.1;
    count.parse().ok()
}

fn run_variant(variant: &Variant, image: &Path, opts: &Options, evidence: &Path) -> Result<String> {
    let dir = evidence.join(variant.name);
    std::fs::create_dir_all(&dir)?;
    let serial = dir.join("serial.log");
    let _ = std::fs::remove_file(&serial);
    let data = dir.join("data.img");
    crate::image::ensure_data_image_mib(&data, opts.data_mib)?;
    if variant.gpt_target {
        write_gpt_target(&data)?;
    }
    let config = qemu::Config {
        network: false,
        image: image.to_path_buf(),
        data_image: data,
        memory_mib: opts.memory_mib,
        headless: true,
        accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.clone()),
        qmp_stdio: false,
        absolute_pointer: false,
    };

    let mut command = qemu::command_with_machine(&config, Some(variant.machine), Some(variant.smp))?;
    let mut child = command.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;

    let outcome = (|| -> Result<String> {
        let log = wait_for(&mut child, &serial, "kernel: boot complete", Duration::from_secs(150))?;
        let mut lines = Vec::new();
        let mut failures = 0usize;
        let ecam = log.lines().find(|line| line.contains("pci: discovered")).is_some_and(|line| line.contains("ECAM"));
        if !variant.require_ecam {
            lines.push(format!("[INFO] MCFG/ECAM path ecam={ecam} (legacy fallback is valid on this model)"));
        }
        let mut check = |name: &str, ok: bool, detail: String| {
            lines.push(format!("[{}] {name} {detail}", if ok { "PASS" } else { "FAIL" }));
            if !ok {
                failures += 1;
            }
        };
        check("ACPI discovery", log.contains("acpi: ACPI rev"), "RSDP/table walk logged".into());
        check("PCI discovery", log.contains("pci: discovered"), "configuration-space scan logged".into());
        check("virtio device enumerated", log.contains("vendor=1af4"), "vendor 1af4 present".into());
        let observed = acpi_cpu_count(&log);
        check(
            "MADT processor count",
            observed == Some(variant.expected_cpus),
            format!("expected {}, observed {observed:?}", variant.expected_cpus),
        );
        if variant.require_ecam {
            check("MCFG/ECAM path", ecam, format!("ecam={ecam}"));
        }
        check("boot self-test marker", log.contains("pci ok"), "pci selftest recorded".into());
        check("ACPI self-test marker", log.contains("acpi ok"), "acpi selftest recorded".into());
        check("sysfs ACPI exposure", log.contains("/sys/acpi:") && log.contains("readable"), "read /sys/acpi in guest".into());
        check("sysfs PCI exposure", log.contains("/sys/pci:") && log.contains("readable"), "read /sys/pci in guest".into());
        check("sysfs net exposure", log.contains("/sys/net:") && log.contains("readable"), "read /sys/net in guest".into());
        check("sysfs install exposure", log.contains("/sys/install:") && log.contains("readable"), "read /sys/install in guest".into());
        check(
            "PCI resource ownership",
            log.contains("virtio-blk: claimed PCI") && log.contains("BAR 0"),
            "exclusive device and BAR claim logged".into(),
        );
        check(
            "PCI failed-probe claim cleanup",
            log.contains("pci: released") && log.contains("virtio-blk: claimed PCI"),
            "the rejected boot-disk probe released its claims".into(),
        );
        check(
            "AHCI/NVMe read-only probe",
            ((log.contains("storage: ahci controller") || log.contains("storage: nvme controller"))
                && log.contains("capability probe only"))
                || log.contains("no NVMe or AHCI controller capability window probed"),
            "controller capability registers read without writes".into(),
        );
        if variant.force_intx {
            check(
                "IOAPIC device route",
                log.contains("ioapic: route gsi=") && log.contains("through IOAPIC GSI"),
                "real INTx line programmed through the IOAPIC".into(),
            );
            if variant.name == "pc-intx-fallback" {
                check(
                    "legacy IRQ fallback",
                    log.contains("completion interrupt verified through the legacy PIC fallback"),
                    "PIIX INTx fallback verified after the IOAPIC route did not deliver".into(),
                );
            } else {
                check(
                    "IOAPIC interrupt delivery",
                    log.contains("completion interrupt verified") && log.contains("INTx IRQ"),
                    "virtio-blk completion arrived through the programmed route".into(),
                );
            }
            check(
                "IOAPIC vector accounting",
                log.contains("INTx IRQ") && log.contains("vector 0x"),
                "vector named in the route log".into(),
            );
        } else {
            check(
                "IOAPIC discovery",
                log.contains("ioapic:") && log.contains("routing available"),
                "topology identified; no GSI programmed".into(),
            );
        }
        check("read-only installer plan", log.contains("installer:") && log.contains("read_only=true"), "installer probe ran".into());
        if variant.gpt_target {
            check(
                "GPT target discovery",
                log.contains("partition_table=gpt") && log.contains("esp_partitions=1"),
                "valid GPT/ESP seen".into(),
            );
            check("destructive install refused", log.contains("destructive=disabled"), "no write path".into());
        }
        check("no kernel fault", !log.contains("KERNEL EXCEPTION") && !log.contains("KERNEL PANIC"), String::new());

        let result = format!(
            "TigerOS hardware variant: {}\nmachine={}\nsmp={}\nchecks={}\nfailures={}\n{}\n",
            variant.name,
            variant.machine,
            variant.smp,
            lines.len(),
            failures,
            lines.join("\n")
        );
        std::fs::write(dir.join("result.txt"), &result)?;
        if failures != 0 {
            return err(format!("{} hardware checks failed", variant.name));
        }
        Ok(result)
    })();

    stop(child);
    if let Err(error) = &outcome {
        // Keep the complete guest log as the primary diagnostic.
        let log = read_log(&serial);
        let tail: Vec<&str> = log.lines().rev().take(30).collect();
        std::fs::write(dir.join("failure.log"), format!("{error}\n\n--- serial tail ---\n{tail:?}\n"))?;
        return err(format!("{}: {error}", variant.name));
    }
    outcome
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    // A focused run is useful while debugging one controller configuration; it
    // does not weaken the normal full-matrix invocation.
    let only = std::env::var("TIGEROS_HW_ONLY").ok().filter(|name| !name.trim().is_empty());
    let variants: Vec<&Variant> = VARIANTS.iter().filter(|variant| only.as_deref().is_none_or(|name| name == variant.name)).collect();
    if variants.is_empty() {
        return err(format!("TIGEROS_HW_ONLY does not name a variant: {}", VARIANTS.iter().map(|v| v.name).collect::<Vec<_>>().join(", ")));
    }
    println!("hardware gate: building the real TigerOS image...");
    let image = crate::build_image(false, &[])?;
    let intx_image = if variants.iter().any(|variant| variant.force_intx) {
        println!("hardware gate: building the IOAPIC INTx test image...");
        Some(crate::build_image_with_apps(false, &["ioapic-intx-test"], None, &[], &[], Some("tigeros-ioapic-intx.img"))?)
    } else {
        None
    };
    let evidence = util::build_dir().join("validation").join("hardware");
    std::fs::create_dir_all(&evidence)?;
    let mut total = 0usize;
    let mut results = Vec::new();
    for variant in &variants {
        println!("hardware gate: booting {} (machine {}, smp {})...", variant.name, variant.machine, variant.smp);
        let boot_image = if variant.force_intx { intx_image.as_deref().ok_or("IOAPIC test image missing")? } else { &image };
        match run_variant(variant, boot_image, opts, &evidence) {
            Ok(result) => {
                total += 1;
                println!("{result}");
                results.push(format!("{} PASS", variant.name));
            }
            Err(error) => {
                results.push(format!("{} FAIL: {error}", variant.name));
                std::fs::write(evidence.join("summary.txt"), results.join("\n") + "\n")?;
                return err(format!("hardware validation failed: {error}"));
            }
        }
    }
    std::fs::write(evidence.join("summary.txt"), results.join("\n") + "\n")?;
    println!("hardware gate: {total}/{} variants passed; evidence {}", variants.len(), evidence.display());
    Ok(())
}

/// Writes a minimal valid protective MBR + GPT with one ESP entry into a
/// disposable data image. This is a fixture for the read-only installer probe;
/// it deliberately creates no filesystem and never touches a host disk.
fn write_gpt_target(path: &Path) -> Result<()> {
    use std::io::{Seek, SeekFrom, Write};

    const SECTOR: u64 = 512;
    const ENTRY_SIZE: usize = 128;
    const ENTRY_COUNT: usize = 128;
    let mut file = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
    let sectors = file.metadata()?.len() / SECTOR;
    if sectors < 4096 {
        return err("GPT target image must be at least 2 MiB");
    }
    let last_lba = sectors - 1;
    let backup_entries_lba = last_lba - 33;
    let mut entries = vec![0u8; ENTRY_COUNT * ENTRY_SIZE];
    let esp_type: [u8; 16] = [0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0x00, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b];
    entries[0..16].copy_from_slice(&esp_type);
    entries[16..32].copy_from_slice(&[0x5a; 16]);
    entries[32..40].copy_from_slice(&2048u64.to_le_bytes());
    entries[40..48].copy_from_slice(&(last_lba - 2048).to_le_bytes());
    for (i, unit) in "TigerOS Install Target".encode_utf16().enumerate() {
        entries[56 + i * 2..58 + i * 2].copy_from_slice(&unit.to_le_bytes());
    }
    let entries_crc = crate::image::crc32(&entries);
    let make_header = |my_lba: u64, alternate: u64, entries_lba: u64| -> Vec<u8> {
        let mut header = vec![0u8; 92];
        header[0..8].copy_from_slice(b"EFI PART");
        header[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        header[12..16].copy_from_slice(&92u32.to_le_bytes());
        header[24..32].copy_from_slice(&my_lba.to_le_bytes());
        header[32..40].copy_from_slice(&alternate.to_le_bytes());
        header[40..48].copy_from_slice(&34u64.to_le_bytes());
        header[48..56].copy_from_slice(&(last_lba - 34).to_le_bytes());
        header[56..72].copy_from_slice(&[0x6b; 16]);
        header[72..80].copy_from_slice(&entries_lba.to_le_bytes());
        header[80..84].copy_from_slice(&(ENTRY_COUNT as u32).to_le_bytes());
        header[84..88].copy_from_slice(&(ENTRY_SIZE as u32).to_le_bytes());
        header[88..92].copy_from_slice(&entries_crc.to_le_bytes());
        let crc = crate::image::crc32(&header);
        header[16..20].copy_from_slice(&crc.to_le_bytes());
        header
    };
    let primary = make_header(1, last_lba, 2);
    let backup = make_header(last_lba, 1, backup_entries_lba);
    let mut mbr = [0u8; SECTOR as usize];
    mbr[446 + 2] = 0x02;
    mbr[446 + 4] = 0xee;
    mbr[446 + 5..446 + 8].copy_from_slice(&[0xff, 0xff, 0xff]);
    mbr[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
    mbr[446 + 12..446 + 16].copy_from_slice(&((sectors - 1).min(u64::from(u32::MAX)) as u32).to_le_bytes());
    mbr[510] = 0x55;
    mbr[511] = 0xaa;

    file.seek(SeekFrom::Start(0))?;
    file.write_all(&mbr)?;
    file.seek(SeekFrom::Start(SECTOR))?;
    file.write_all(&primary)?;
    file.seek(SeekFrom::Start(2 * SECTOR))?;
    file.write_all(&entries)?;
    file.seek(SeekFrom::Start(backup_entries_lba * SECTOR))?;
    file.write_all(&entries)?;
    file.seek(SeekFrom::Start(last_lba * SECTOR))?;
    file.write_all(&backup)?;
    file.sync_all()?;
    Ok(())
}
