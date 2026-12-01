//! `cargo xtask hardware`: boot the real StoatOS image on several QEMU machine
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
    /// Optional variant filter used by `cargo xtask smp`; the environment
    /// variable remains available for focused debugging runs.
    pub only: Option<Vec<String>>,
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
    /// Attach a disposable SATA disk with fixed sectors and use the test kernel
    /// that checks the bytes returned by the AHCI driver.
    ahci_test: bool,
    /// Attach a disposable NVMe namespace with fixed sectors and use the test
    /// kernel that checks the bytes returned by the NVMe driver.
    nvme_test: bool,
    /// Boot the image whose `/etc/startup-apps` names the four-thread Ring 3
    /// acceptance program, which is launched through the ordinary loader.
    smp_user_test: bool,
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
        ahci_test: false,
        nvme_test: false,
        smp_user_test: false,
    },
    Variant {
        name: "q35-smp4",
        machine: "q35,vmport=off",
        smp: "4",
        expected_cpus: 4,
        require_ecam: true,
        gpt_target: false,
        force_intx: false,
        ahci_test: false,
        nvme_test: false,
        smp_user_test: false,
    },
    Variant {
        name: "pc-smp2",
        machine: "pc",
        smp: "2",
        expected_cpus: 2,
        require_ecam: false,
        gpt_target: false,
        force_intx: false,
        ahci_test: false,
        nvme_test: false,
        smp_user_test: false,
    },
    Variant {
        name: "q35-gpt-target",
        machine: "q35,vmport=off",
        smp: "2",
        expected_cpus: 2,
        require_ecam: true,
        gpt_target: true,
        force_intx: false,
        ahci_test: false,
        nvme_test: false,
        smp_user_test: false,
    },
    Variant {
        name: "q35-ioapic-intx",
        machine: "q35,vmport=off",
        smp: "1",
        expected_cpus: 1,
        require_ecam: true,
        gpt_target: false,
        force_intx: true,
        ahci_test: false,
        nvme_test: false,
        smp_user_test: false,
    },
    Variant {
        name: "q35-ioapic-intx-smp2",
        machine: "q35,vmport=off",
        smp: "2",
        expected_cpus: 2,
        require_ecam: true,
        gpt_target: false,
        force_intx: true,
        ahci_test: false,
        nvme_test: false,
        smp_user_test: false,
    },
    Variant {
        name: "q35-ahci-read",
        machine: "q35,vmport=off",
        smp: "1",
        expected_cpus: 1,
        require_ecam: true,
        gpt_target: false,
        force_intx: false,
        ahci_test: true,
        nvme_test: false,
        smp_user_test: false,
    },
    Variant {
        name: "q35-nvme-read",
        machine: "q35,vmport=off",
        smp: "1",
        expected_cpus: 1,
        require_ecam: true,
        gpt_target: false,
        force_intx: false,
        ahci_test: false,
        nvme_test: true,
        smp_user_test: false,
    },
    Variant {
        name: "q35-xhci",
        machine: "q35,vmport=off",
        smp: "1",
        expected_cpus: 1,
        require_ecam: true,
        gpt_target: false,
        force_intx: false,
        ahci_test: false,
        nvme_test: false,
        smp_user_test: false,
    },
    Variant {
        name: "q35-usb-hid-fs",
        machine: "q35,vmport=off",
        smp: "1",
        expected_cpus: 1,
        require_ecam: true,
        gpt_target: false,
        force_intx: false,
        ahci_test: false,
        nvme_test: false,
        smp_user_test: false,
    },
    Variant {
        name: "q35-usb-hid",
        machine: "q35,vmport=off",
        smp: "1",
        expected_cpus: 1,
        require_ecam: true,
        gpt_target: false,
        force_intx: false,
        ahci_test: false,
        nvme_test: false,
        smp_user_test: false,
    },
    Variant {
        name: "pc-intx-fallback",
        machine: "pc",
        smp: "1",
        expected_cpus: 1,
        require_ecam: false,
        gpt_target: false,
        force_intx: true,
        ahci_test: false,
        nvme_test: false,
        smp_user_test: false,
    },
    Variant {
        name: "q35-smp2-user",
        machine: "q35,vmport=off",
        smp: "2",
        expected_cpus: 2,
        require_ecam: true,
        gpt_target: false,
        force_intx: false,
        ahci_test: false,
        nvme_test: false,
        smp_user_test: true,
    },
    Variant {
        name: "q35-smp4-user",
        machine: "q35,vmport=off",
        smp: "4",
        expected_cpus: 4,
        require_ecam: true,
        gpt_target: false,
        force_intx: false,
        ahci_test: false,
        nvme_test: false,
        smp_user_test: true,
    },
    Variant {
        name: "q35-smp8-user",
        machine: "q35,vmport=off",
        smp: "8",
        expected_cpus: 8,
        require_ecam: true,
        gpt_target: false,
        force_intx: false,
        ahci_test: false,
        nvme_test: false,
        smp_user_test: true,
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

/// Parses the AP startup line so a four-vCPU boot is only accepted when three
/// secondary processors actually reached the online handshake.
fn secondary_online(log: &str) -> Option<usize> {
    let line = log.lines().find(|line| line.contains("secondary processor(s) online"))?;
    let before = line.split(" secondary processor(s) online").next()?;
    before.rsplit_once(' ').and_then(|(_, count)| count.parse().ok())
}

fn gate_secondary_online(log: &str) -> Option<usize> {
    let line = log.lines().find(|line| line.contains("AP startup gate:"))?;
    let before = line.split(" secondary CPU(s) online").next()?;
    before.rsplit_once(' ').and_then(|(_, count)| count.parse().ok())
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
    let sata = if variant.ahci_test {
        let path = dir.join("sata.img");
        write_ahci_target(&path)?;
        Some(path)
    } else {
        None
    };
    let nvme = if variant.nvme_test {
        let path = dir.join("nvme.img");
        write_nvme_target(&path)?;
        Some(path)
    } else {
        None
    };
    let usb_test = variant.name == "q35-usb-hid" || variant.name == "q35-usb-hid-fs";
    let config = qemu::Config {
        network: false,
        image: image.to_path_buf(),
        data_image: data,
        memory_mib: opts.memory_mib,
        headless: true,
        accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.clone()),
        qmp_stdio: usb_test,
        absolute_pointer: false,
    };

    let mut command = qemu::command_with_storage(
        &config,
        Some(variant.machine),
        Some(variant.smp),
        sata.as_deref(),
        nvme.as_deref(),
        variant.name == "q35-xhci" || usb_test,
        variant.name == "q35-usb-hid-fs",
    )?;
    let mut child = command.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;

    let outcome = (|| -> Result<String> {
        // The acceptance program runs concurrently with the desktop. Waiting
        // only for "boot complete" would stop QEMU while its four threads are
        // still inside their 500 ms measurement.
        let first = if variant.smp_user_test { "smp-test: PASS" } else { "kernel: boot complete" };
        let mut log = wait_for(&mut child, &serial, first, Duration::from_secs(150))?;
        if variant.smp_user_test {
            wait_for(&mut child, &serial, "smp-mem-test: PASS", Duration::from_secs(150))?;
            wait_for(&mut child, &serial, "smp-exit-test: PASS", Duration::from_secs(150))?;
            log = wait_for(&mut child, &serial, "kernel: boot complete", Duration::from_secs(150))?;
        }
        if usb_test {
            // PS/2 is absent from this test build, so every host event below
            // can only reach the guest through the real xHCI HID path. This
            // drives the actual emulated USB keyboard and mouse, not a kernel
            // side-channel.
            let mut qmp = qemu::Qmp::from_child(&mut child)?;
            let usb_info = qmp.execute(r#"{"execute":"human-monitor-command","arguments":{"command-line":"info usb"}}"#)?;
            println!("hardware gate: QEMU USB inventory: {usb_info}");
            // QMP's legacy send-key path targets the unbound legacy handler.
            // The input-send-event display route reaches the USB keyboard
            // explicitly bound to video0 in the QEMU command line.
            qmp.type_text_on("video0", "H")?;
            qmp.key_event_on("video0", "backspace", true)?;
            qmp.key_event_on("video0", "backspace", false)?;
            qmp.type_text_on("video0", "help")?;
            qmp.key_event_on("video0", "ret", true)?;
            qmp.key_event_on("video0", "ret", false)?;
            std::thread::sleep(Duration::from_millis(300));
            qmp.type_text_on("video0", "open about")?;
            std::thread::sleep(Duration::from_millis(250));
            qmp.key_event_on("video0", "ret", true)?;
            qmp.key_event_on("video0", "ret", false)?;
            std::thread::sleep(Duration::from_millis(500));
            let shot = dir.join("desktop-usb.png");
            qmp.screendump(&shot, "png")?;
            let mice = qmp.execute(r#"{"execute":"query-mice"}"#)?;
            println!("hardware gate: QEMU mice: {mice}");
            qmp.select_usb_mouse()?;
            qmp.mouse_move(120, 60)?;
            qmp.click("left")?;
            qmp.wheel(true)?;
            std::thread::sleep(Duration::from_millis(900));
            // Remove and re-attach the emulated mouse. The kernel must release
            // its button state, drop the slot, then enumerate the new device.
            qmp.execute(r#"{"execute":"device_del","arguments":{"id":"usbmouse"}}"#)?;
            std::thread::sleep(Duration::from_millis(2_600));
            qmp.execute(r#"{"execute":"device_add","arguments":{"driver":"usb-mouse","bus":"xhci.0","id":"usbmouse"}}"#)?;
            std::thread::sleep(Duration::from_millis(3_000));
            log = read_log(&serial);
        }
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
        if variant.expected_cpus > 1 {
            let wanted = variant.expected_cpus - 1;
            let online = secondary_online(&log);
            let gate = gate_secondary_online(&log);
            check("secondary processors online", online == Some(wanted), format!("expected {wanted}, observed {online:?}"));
            // Every AP, not merely the first one, must acknowledge a real TLB
            // broadcast. This is what distinguishes an eight-vCPU boot from a
            // two-vCPU boot that happens to start all configured CPUs.
            let tlb_acks = log
                .lines()
                .find(|line| line.contains("smp: TLB shootdown test:"))
                .and_then(|line| line.split("TLB shootdown test: ").nth(1))
                .and_then(|tail| tail.split_whitespace().next())
                .and_then(|value| value.parse::<usize>().ok());
            check(
                "AP startup handshake and IPI acknowledgement",
                gate == Some(wanted) && tlb_acks == Some(wanted) && log.contains("IPI acknowledged"),
                format!("startup gate={gate:?}, TLB acknowledgements={tlb_acks:?}/{wanted}"),
            );
        } else {
            check("single-CPU fallback", secondary_online(&log) == Some(0), "no secondary processor was released".into());
        }
        if variant.smp_user_test {
            let distinct = log
                .lines()
                .find(|line| line.contains("smp-test: distinct_cpus="))
                .and_then(|line| line.split("distinct_cpus=").nth(1))
                .and_then(|tail| tail.split_whitespace().next())
                .and_then(|value| value.parse::<usize>().ok());
            let per_thread = log.matches("smp-test: thread=").count();
            // A four-vCPU boot must show at least three real processors in the
            // workload; a two-vCPU boot must show both. Two threads on one CPU
            // and one thread on another is a failure, not partial success.
            let required = if variant.expected_cpus >= 4 { 3 } else { 2 };
            check(
                "Ring 3 threads completed on multiple CPUs",
                log.contains("smp-test: PASS") && per_thread >= 4 && distinct.is_some_and(|cpus| cpus >= required),
                format!("required {required} distinct CPUs, observed {distinct:?}, {per_thread} thread line(s)"),
            );
            check(
                "SMP workload produced real execution",
                log.contains("iterations=") && !log.contains("smp-test: FAIL"),
                "four CPU-bound threads ran to completion and joined".into(),
            );
            let mem_distinct = log
                .lines()
                .find(|line| line.contains("smp-mem-test: distinct_cpus="))
                .and_then(|line| line.split("distinct_cpus=").nth(1))
                .and_then(|tail| tail.split_whitespace().next())
                .and_then(|value| value.parse::<usize>().ok());
            check(
                "concurrent page allocation and release",
                log.contains("smp-mem-test: PASS")
                    && log.contains("threads=4 rounds=2400 errors=0")
                    && mem_distinct.is_some_and(|cpus| cpus >= required),
                format!("required {required} distinct CPUs, observed {mem_distinct:?}, 2400 alloc/free rounds, no data errors"),
            );
            check(
                "cross-CPU copy-on-write isolation",
                log.contains("smp-mem-test: COW PASS") && log.contains("cross_cpu=") && !log.contains("smp-mem-test: COW FAIL"),
                "a forked child faulted its own copy on another CPU and neither side observed the other's write".into(),
            );
            check(
                "process-group teardown under concurrent exits",
                log.contains("smp-exit-test: PASS rounds=40") && !log.contains("smp-exit-test: FAIL"),
                "40 child groups each terminated while four Ring 3 workers could still be running".into(),
            );
            check(
                "userspace panic-safety probes",
                log.contains("panic-safety probes PASS mmap mremap mprotect munmap madvise sigaltstack shm socket gui abi"),
                "malformed syscall, mapping, IPC and GUI inputs returned errors without a kernel abort".into(),
            );
        }
        if variant.require_ecam {
            check("MCFG/ECAM path", ecam, format!("ecam={ecam}"));
        }
        check("boot self-test marker", log.contains("pci ok"), "pci selftest recorded".into());
        check(
            "driver MMIO bounds self-test",
            log.contains("driver MMIO bounds: PASS"),
            "hostile NVMe stride and xHCI capability windows rejected by the driver arithmetic".into(),
        );
        check("ACPI self-test marker", log.contains("acpi ok"), "acpi selftest recorded".into());
        check("sysfs ACPI exposure", log.contains("/sys/acpi:") && log.contains("readable"), "read /sys/acpi in guest".into());
        check("sysfs PCI exposure", log.contains("/sys/pci:") && log.contains("readable"), "read /sys/pci in guest".into());
        check("sysfs net exposure", log.contains("/sys/net:") && log.contains("readable"), "read /sys/net in guest".into());
        check("sysfs install exposure", log.contains("/sys/install:") && log.contains("readable"), "read /sys/install in guest".into());
        check("sysfs block exposure", log.contains("/sys/block:") && log.contains("readable"), "read /sys/block in guest".into());
        check("sysfs USB exposure", log.contains("/sys/usb:") && log.contains("readable"), "read /sys/usb in guest".into());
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
        if variant.name == "q35-xhci" || usb_test {
            check(
                "xHCI controller initialization",
                log.contains("xhci: controller") && log.contains("; running"),
                "controller reset and rings started".into(),
            );
            check(
                "xHCI connected USB ports",
                log.contains("xhci: port") && log.contains("connected speed=") && log.contains("reset_ok=true"),
                "USB keyboard/mouse ports connected and reset".into(),
            );
            check(
                "USB descriptor control transfers",
                log.contains("xhci: device slot=1 vendor=0627 product=0001")
                    && log.contains("xhci: configuration slot=1 value=1 interface=0 class=3 subclass=1 protocol=1")
                    && log.contains("xhci: configuration slot=2 value=1 interface=0 class=3 subclass=1 protocol=2"),
                "real device/configuration descriptors read through EP0".into(),
            );
            check(
                "USB configuration and endpoint",
                log.contains("class=3 endpoint=0x81 dci=3 max_packet=8") && log.contains("class=3 endpoint=0x81 dci=3 max_packet=4"),
                "HID boot interfaces selected; interrupt-IN endpoints configured".into(),
            );
            check(
                "USB HID report descriptors",
                log.contains("HID report descriptor slot=1")
                    && log.contains("bytes=63")
                    && log.contains("HID report descriptor slot=2")
                    && log.contains("bytes=52"),
                "interface-recipient class descriptor read and bounded".into(),
            );
            check(
                "USB HID inventory",
                log.contains("USB HID ready:") && log.contains("keyboard") && log.contains("mouse"),
                "keyboard and mouse bound to stoat-usb-hid".into(),
            );
            if usb_test {
                check(
                    "USB keyboard interrupt-IN input",
                    log.contains("xhci: keyboard report") && log.contains("modifiers=0x02"),
                    "real boot-keyboard reports arrived, including Shift".into(),
                );
                check(
                    "USB keyboard typed into Terminal",
                    log.contains("terminal: exec: help"),
                    "guest Terminal executed text produced by USB input".into(),
                );
                check(
                    "USB keyboard release",
                    log.contains("usages=[00, 00, 00, 00, 00, 00]"),
                    "key-release report reached the input decoder".into(),
                );
                check(
                    "USB keyboard opened a native app",
                    log.contains("terminal: exec: open about") && log.contains("System Information running in Ring 3"),
                    "USB typing launched the System information application".into(),
                );
                check("USB mouse interrupt-IN input", log.contains("xhci: mouse event Move"), "relative HID movement decoded".into());
                check(
                    "USB mouse button delivered to StoatGlass",
                    log.contains("desktop: pointer button event ButtonDown(Left)"),
                    "desktop received the USB mouse click".into(),
                );
                check(
                    "USB mouse click focused a native window",
                    log.contains("desktop: pointer button event ButtonDown(Left)") && log.contains("wm: focus window 1"),
                    "StoatGlass focus changed through the USB click".into(),
                );
                check(
                    "USB mouse release delivered to StoatGlass",
                    log.contains("desktop: pointer button event ButtonUp(Left)"),
                    "button release reached the desktop".into(),
                );
                check("USB mouse wheel", log.contains("mouse event Scroll"), "wheel report decoded".into());
                check(
                    "USB disconnect cleanup",
                    log.contains("xhci: device disconnected") && log.contains("input released"),
                    "slot removed and held input released".into(),
                );
                check(
                    "USB reconnect enumeration",
                    log.matches("xhci: mouse ready").count() >= 2 && log.contains("USB HID device attached"),
                    "re-attached mouse re-enumerated through xHCI".into(),
                );
            }
        }
        if variant.nvme_test {
            check(
                "NVMe controller initialization",
                log.contains("nvme: controller") && log.contains("initializing admin/I-O queues"),
                "controller reset and queue setup logged".into(),
            );
            check("NVMe namespace discovery", log.contains("nvme: namespace 1 ready:"), "namespace capacity and LBA size reported".into());
            check(
                "NVMe known sector 0",
                log.contains("nvme: test") && log.contains("sector0=true"),
                "fixed marker read through PRP1".into(),
            );
            check("NVMe known marker sector", log.contains("sector1=true"), "second fixed marker read at LBA 34".into());
            check(
                "NVMe GPT discovery",
                log.contains("installer: nvme0n1:") && log.contains("partition_table=gpt") && log.contains("esp_partitions=1"),
                "read-only GPT/ESP partition plan".into(),
            );
            check(
                "NVMe repeated reads",
                log.contains("repeat_reads=3") && log.contains("repeat_ok=true"),
                "three additional identical reads without controller reset".into(),
            );
            check(
                "NVMe invalid request rejection",
                log.contains("invalid_lba_rejected=true") && log.contains("unaligned_rejected=true"),
                "out-of-range and unaligned reads returned errors".into(),
            );
            check(
                "NVMe in common registry",
                log.contains("name=nvme0n1 controller=nvme") && log.contains("read_only=true"),
                "NVMe namespace present in /sys/block".into(),
            );
        }
        if variant.ahci_test {
            check(
                "AHCI controller initialization",
                log.contains("ahci: controller") && log.contains("initialized (polling)"),
                "HBA reset and port discovery logged".into(),
            );
            check("AHCI known sector 0", log.contains("sector0=true"), "fixed marker read through the block interface".into());
            check("AHCI known marker sector", log.contains("sector1=true"), "second fixed marker read at LBA 34".into());
            check(
                "AHCI GPT discovery",
                log.contains("installer: sata0:") && log.contains("partition_table=gpt") && log.contains("esp_partitions=1"),
                "read-only GPT/ESP partition plan".into(),
            );
            check(
                "AHCI repeated reads",
                log.contains("repeat_reads=3") && log.contains("repeat_ok=true"),
                "three additional identical reads".into(),
            );
            check(
                "AHCI invalid request rejection",
                log.contains("invalid_lba_rejected=true") && log.contains("unaligned_rejected=true"),
                "out-of-range and unaligned reads returned errors".into(),
            );
            check(
                "blocks in common registry",
                log.contains("name=sata0 controller=ahci") && log.contains("read_only=true"),
                "AHCI unit present in /sys/block".into(),
            );
            check(
                "virtio data inspection",
                log.contains("block: STOATDATA sector 0 read through common interface"),
                "same read path used for virtio-blk".into(),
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
        // A barrier that returns without every AP acknowledgement must not be
        // hidden behind an otherwise green boot: deferred frames remain safe,
        // but the user mapping was not synchronously revoked on every CPU.
        let barrier_failures = log
            .lines()
            .filter(|line| {
                line.contains("live TLB barrier after syscall")
                    || line.contains("CPUs acknowledged sequence")
                    || line.contains("acknowledged the TLB barrier")
            })
            .count();
        check("TLB barrier completion", barrier_failures == 0, format!("{barrier_failures} incomplete barrier(s) reported"));

        let result = format!(
            "StoatOS hardware variant: {}\nmachine={}\nsmp={}\nchecks={}\nfailures={}\n{}\n",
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
    let only: Vec<String> = match opts.only.clone() {
        Some(names) => names,
        None => std::env::var("STOATOS_HW_ONLY")
            .ok()
            .map(|names| names.split(',').map(|name| name.trim().to_owned()).filter(|name| !name.is_empty()).collect())
            .unwrap_or_default(),
    };
    let variants: Vec<&Variant> =
        VARIANTS.iter().filter(|variant| only.is_empty() || only.iter().any(|name| name == variant.name)).collect();
    if variants.is_empty() {
        return err(format!("STOATOS_HW_ONLY does not name a variant: {}", VARIANTS.iter().map(|v| v.name).collect::<Vec<_>>().join(", ")));
    }
    println!("hardware gate: building the real StoatOS image...");
    crate::set_image_profile(crate::ImageProfile::Product);
    let image = crate::build_image(false, &[])?;
    let smp_user_image = if variants.iter().any(|variant| variant.smp_user_test) {
        println!("hardware gate: building the four-thread userspace SMP image...");
        crate::set_image_profile(crate::ImageProfile::Smp);
        let previous = crate::LARGE_PAYLOAD_OK.swap(opts.memory_mib >= 512, std::sync::atomic::Ordering::Relaxed);
        let fixture = crate::build_image_with_resources(
            false,
            &[],
            None,
            &[],
            &[],
            Some("stoatos-smp-user.img"),
            &[("/etc/startup-apps".to_string(), b"smp-test\nsmp-mem-test\nsmp-exit-test\n".to_vec())],
        );
        crate::LARGE_PAYLOAD_OK.store(previous, std::sync::atomic::Ordering::Relaxed);
        crate::set_image_profile(crate::ImageProfile::Product);
        Some(fixture?)
    } else {
        None
    };
    let intx_image = if variants.iter().any(|variant| variant.force_intx) {
        println!("hardware gate: building the IOAPIC INTx test image...");
        Some(crate::build_image_with_apps(false, &["ioapic-intx-test"], None, &[], &[], Some("stoatos-ioapic-intx.img"))?)
    } else {
        None
    };
    let ahci_image = if variants.iter().any(|variant| variant.ahci_test) {
        println!("hardware gate: building the AHCI read-test image...");
        Some(crate::build_image_with_apps(false, &["ahci-test"], None, &[], &[], Some("stoatos-ahci-test.img"))?)
    } else {
        None
    };
    let nvme_image = if variants.iter().any(|variant| variant.nvme_test) {
        println!("hardware gate: building the NVMe read-test image...");
        Some(crate::build_image_with_apps(false, &["nvme-test"], None, &[], &[], Some("stoatos-nvme-test.img"))?)
    } else {
        None
    };
    let usb_image = if variants.iter().any(|variant| variant.name == "q35-usb-hid" || variant.name == "q35-usb-hid-fs") {
        println!("hardware gate: building the PS/2-isolated USB HID acceptance image...");
        Some(crate::build_image_with_apps(false, &["usb-input-test"], None, &[], &[], Some("stoatos-usb-hid-test.img"))?)
    } else {
        None
    };
    let evidence = util::build_dir().join("validation").join("hardware");
    std::fs::create_dir_all(&evidence)?;
    let mut total = 0usize;
    let mut results = Vec::new();
    for variant in &variants {
        println!("hardware gate: booting {} (machine {}, smp {})...", variant.name, variant.machine, variant.smp);
        let boot_image = if variant.smp_user_test {
            smp_user_image.as_deref().ok_or("userspace SMP test image missing")?
        } else if variant.force_intx {
            intx_image.as_deref().ok_or("IOAPIC test image missing")?
        } else if variant.ahci_test {
            ahci_image.as_deref().ok_or("AHCI test image missing")?
        } else if variant.nvme_test {
            nvme_image.as_deref().ok_or("NVMe test image missing")?
        } else if variant.name == "q35-usb-hid" || variant.name == "q35-usb-hid-fs" {
            usb_image.as_deref().ok_or("USB HID test image missing")?
        } else {
            &image
        };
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

/// Writes the fixed sector contents the AHCI guest test expects. The image is
/// 32 KiB and only used as a disposable QEMU SATA disk.
fn write_ahci_target(path: &Path) -> Result<()> {
    write_test_disk(path, b"STOATAHCI-TEST0", b"STOATAHCI-TEST1", 0x51)
}

/// Writes the fixed sector contents the NVMe guest test expects. One MiB is
/// QEMU's practical minimum fixture size; it is still a disposable image.
fn write_nvme_target(path: &Path) -> Result<()> {
    write_test_disk(path, b"STOATNVME-TEST0", b"STOATNVME-TEST1", 0x55)
}

/// Builds a 1 MiB disposable disk with fixed marker sectors and a valid
/// protective MBR + GPT containing one ESP. Sector 0 and LBA 34 carry the two
/// markers; the GPT header/entries live at LBAs 1/2 and their backup at the end.
fn write_test_disk(path: &Path, marker0: &[u8; 15], marker1: &[u8; 15], fill: u8) -> Result<()> {
    use std::io::Write;

    const SECTOR: usize = 512;
    const SECTORS: usize = 2048;
    const FIRST_LBA: u64 = 34;
    const ENTRY_SIZE: usize = 128;
    const ENTRY_COUNT: usize = 128;
    let mut image = vec![0u8; SECTORS * SECTOR];
    image[..15].copy_from_slice(marker0);
    for (index, byte) in image[15..SECTOR].iter_mut().enumerate() {
        *byte = fill.wrapping_add((index % 251) as u8);
    }
    let marker1_offset = FIRST_LBA as usize * SECTOR;
    image[marker1_offset..marker1_offset + 15].copy_from_slice(marker1);
    for (index, byte) in image[marker1_offset + 15..marker1_offset + SECTOR].iter_mut().enumerate() {
        *byte = fill ^ (index % 253) as u8;
    }

    let last_lba = (SECTORS - 1) as u64;
    let table_last = last_lba - 34;
    let mut entries = vec![0u8; ENTRY_COUNT * ENTRY_SIZE];
    let esp_type: [u8; 16] = [0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0x00, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b];
    entries[0..16].copy_from_slice(&esp_type);
    entries[16..32].copy_from_slice(&[0x5a; 16]);
    entries[32..40].copy_from_slice(&FIRST_LBA.to_le_bytes());
    entries[40..48].copy_from_slice(&table_last.to_le_bytes());
    for (i, unit) in "StoatOS Test".encode_utf16().enumerate() {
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
        header[40..48].copy_from_slice(&FIRST_LBA.to_le_bytes());
        header[48..56].copy_from_slice(&(last_lba - FIRST_LBA).to_le_bytes());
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
    let backup = make_header(last_lba, 1, last_lba - 33);
    let mut mbr = [0u8; SECTOR];
    mbr[..15].copy_from_slice(marker0);
    mbr[446 + 2] = 0x02;
    mbr[446 + 4] = 0xee;
    mbr[446 + 5..446 + 8].copy_from_slice(&[0xff, 0xff, 0xff]);
    mbr[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
    mbr[446 + 12..446 + 16].copy_from_slice(&((SECTORS - 1) as u32).to_le_bytes());
    mbr[510] = 0x55;
    mbr[511] = 0xaa;
    image[..SECTOR].copy_from_slice(&mbr);
    image[SECTOR..SECTOR + 92].copy_from_slice(&primary);
    image[2 * SECTOR..2 * SECTOR + entries.len()].copy_from_slice(&entries);
    let backup_entries = (last_lba - 33) as usize * SECTOR;
    image[backup_entries..backup_entries + entries.len()].copy_from_slice(&entries);
    let backup_header = last_lba as usize * SECTOR;
    image[backup_header..backup_header + 92].copy_from_slice(&backup);

    let mut file = std::fs::File::create(path)?;
    file.write_all(&image)?;
    file.sync_all()?;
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
    for (i, unit) in "StoatOS Install Target".encode_utf16().enumerate() {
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
