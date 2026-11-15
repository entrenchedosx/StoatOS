# TigerOS general-purpose OS capability matrix

TigerOS 3.1 is an independent x86-64 operating system, not a Firefox appliance.
This document is the durable capability and evidence record. It distinguishes
what has actually run from what is only designed, and it keeps the QEMU-based
evidence separate from physical-hardware claims.

Status vocabulary:

* **GUEST-VERIFIED** — exercised by a real TigerOS guest on QEMU/OVMF; the
  command and log are named below.
* **PHYSICAL-HARDWARE-VERIFIED** — exercised on a real machine. *No entry has
  this status yet.*
* **HOST-TESTED** — pure host-side parsing/unit tests only.
* **PARTIAL** — a real foundation exists, but a stated part is missing or its
  behaviour has not been exercised end to end.
* **BLOCKED** — implementation or verification needs hardware, a firmware
  fixture, a safe write path, or a prerequisite that is not present.
* **NOT IMPLEMENTED** — no claim is made.

QEMU is useful for firmware variation, not proof of physical compatibility.
The current host is Windows 11 with QEMU 11.1/OVMF and TCG; WHPX was not used.
Nothing in this document is a compatibility guarantee for a particular PC.

## How to reproduce the current evidence

```text
cargo test -p tiger-util acpi::
cargo test -p tiger-util disk::
cargo xtask hardware --tcg --mem 512
cargo check -p tiger-kernel
cargo check -p xtask
```

The hardware gate boots the real built image four times:

| Variant | Machine | vCPUs exposed | Purpose |
| --- | --- | --- | --- |
| `q35-smp1` | q35 | 1 | ECAM, ACPI baseline |
| `q35-smp4` | q35 | 4 | MADT CPU topology without claiming SMP |
| `pc-smp2` | pc | 2 | legacy PCI configuration fallback |
| `q35-gpt-target` | q35 | 2 | read-only GPT/ESP installation-plan fixture |

Evidence is retained under `build/validation/hardware/<variant>/serial.log`,
`result.txt` and `summary.txt`. The latest run passed **4/4 variants**; see
[VALIDATION.md](VALIDATION.md).

## Boot, firmware and platform

| Capability | Status | Source / evidence | Limits |
| --- | --- | --- | --- |
| UEFI boot through Limine | GUEST-VERIFIED | existing image path; all hardware variants logged a boot and desktop | QEMU/OVMF only; physical UEFI is BLOCKED |
| BIOS/legacy boot | NOT IMPLEMENTED | no BIOS stage in the image | — |
| Firmware memory map validation | GUEST-VERIFIED | existing boot validation; hardware boots pass | physical firmware variants unverified |
| RSDP discovery and validation | GUEST-VERIFIED | `kernel/src/acpi.rs`; `acpi: ACPI rev 2 XSDT...` in all variants | only the bootloader-provided RSDP is tried |
| RSDT/XSDT and SDT checksums | GUEST-VERIFIED, HOST-TESTED | `crates/tiger-util/src/acpi.rs`; malformed/truncated tests | no AML interpreter |
| FADT/FACP parsing and S5 | PARTIAL | existing S5 power-off plus expanded FADT parse | no general power management, sleep states or GPE handling |
| MADT processor/APIC topology | GUEST-VERIFIED | `kernel/src/acpi.rs`; 4 enabled CPUs observed on `q35-smp4` | the kernel still brings only the bootstrap CPU online |
| MADT interrupt-source overrides | PARTIAL | parsed and exposed in `/sys/acpi` | no IOAPIC routing uses them yet |
| MCFG/ECAM discovery | GUEST-VERIFIED | `q35` logs a segment 0 ECAM range; `pc` logs legacy fallback | only the selected first range is probed; arbitrary segments untested |
| HPET discovery | GUEST-VERIFIED, HOST-TESTED | HPET present in the q35/pc logs; parser unit test | not programmed as a timer |
| ACPI AML interpretation | NOT IMPLEMENTED | — | AML namespace, GPE, thermal, battery, fan and power management are absent |

## PCI/PCIe and device discovery

| Capability | Status | Source / evidence | Limits |
| --- | --- | --- | --- |
| ECAM configuration-space access | GUEST-VERIFIED | `kernel/src/pci.rs`; q35 logs ECAM segment 0 | bus windows are mapped one 1 MiB window at a time |
| Legacy CF8/CFC fallback | GUEST-VERIFIED | `pc-smp2` logs legacy configuration space | only bus 0 is reached when firmware provides no ECAM |
| Bus/device/function/vendor/device/class enumeration | GUEST-VERIFIED | 8 devices enumerated on both q35 and pc, including real virtio/VGA/ICH9 IDs | no hotplug or rescan |
| BAR decoding | GUEST-VERIFIED | `/sys/pci` and serial device lines show I/O, 32-bit and 64-bit BARs | BARs are read, not assigned; no resource arbitration |
| MSI/MSI-X capability discovery | GUEST-VERIFIED | capability walk in `kernel/src/pci.rs`; vectors reported where present | generic MSI/MSI-X allocation and masking are not implemented |
| PCI bridge secondary-bus scanning | PARTIAL | bounded queue and type-1 bridge detection in `pci.rs` | QEMU variants have no populated root port to exercise this end to end |
| Device registry and stable ownership | PARTIAL | immutable boot-time `Registry` exposed through `/sys/pci` | no driver binding, refcounted ownership or unplug lifecycle |
| Malformed PCI metadata handling | PARTIAL | bounded capability loop and safe defaults; ACPI/disk malformed fixtures are host-tested | no synthetic PCI configuration-space fault injector yet |
| `/sys/pci` exposure | GUEST-VERIFIED | `kernel/src/fs.rs` reads `/sys/pci` in the guest and logs its size | snapshot only, not a live hotplug view |

## Interrupts, timers and SMP foundations

| Capability | Status | Source / evidence | Limits |
| --- | --- | --- | --- |
| Local APIC virtual wire for the PIC | GUEST-VERIFIED | existing `kernel/src/arch/apic.rs`; all desktop boots | legacy PIC remains the interrupt source |
| IOAPIC identification | GUEST-VERIFIED | `arch::apic::init_ioapics`; log `1 IOAPIC(s) identified; redirection remains disabled` | only ID/version/redirection count is read |
| IOAPIC redirection and MADT overrides applied | NOT IMPLEMENTED | — | no half-enabled routing was added |
| LAPIC timer and timer calibration | NOT IMPLEMENTED | PIT/TSC clock remains authoritative | — |
| MSI-X | PARTIAL | existing virtio-blk MSI-X path | hand-programmed vector for one driver; no generic allocator |
| Generic IRQ registration/ownership/cleanup | PARTIAL | existing fixed IRQ counters and device interrupts | no dynamic resource allocator |
| SMP execution | NOT IMPLEMENTED | MADT reports multiple processors; kernel boots only the bootstrap CPU | no AP startup, per-CPU data, IPIs, TLB shootdown or SMP scheduling |
| Safe deferred work | PARTIAL | existing kernel threads and filesystem worker | no generalized workqueue API |

## Storage, installation and data safety

| Capability | Status | Source / evidence | Limits |
| --- | --- | --- | --- |
| virtio-blk read/write/flush | GUEST-VERIFIED | existing persistent `/home`; hardware boots mount it | legacy transport only |
| AHCI/SATA driver | NOT IMPLEMENTED | PCI class is visible only as metadata | no controller initialization |
| NVMe driver | NOT IMPLEMENTED | PCI class is visible only as metadata | no queues or namespace handling |
| USB mass storage | NOT IMPLEMENTED | — | no USB stack |
| MBR parsing | GUEST-VERIFIED, HOST-TESTED | `crates/tiger-util/src/disk.rs`; bounded host tests | read-only |
| GPT parsing and validation | GUEST-VERIFIED, HOST-TESTED | `q35-gpt-target` sees one GPT/ESP; header/entry CRC tests | primary table only; backup fallback not implemented |
| Installation target discovery | PARTIAL | `/sys/install` reports the attached TIGERDATA device, capacity, table and partitions | currently the boot's persistent-home device; no arbitrary target picker |
| Non-destructive installation plan | GUEST-VERIFIED | `kernel/src/installer.rs`; log `partition_table=gpt partitions=1 esp_partitions=1 destructive=disabled read_only=true` | plan text only; no boot-entry or filesystem-layout planner |
| Destructive partitioning/formatting | BLOCKED | deliberately no write path or confirmation UI | must remain disabled until the full safety design and disposable-disk tests exist |
| GPT backup-table recovery | NOT IMPLEMENTED | primary parser only | — |
| UEFI boot entries/installer | NOT IMPLEMENTED | — | no ESP writer or `efibootmgr` equivalent |

The installer probe is read-only by construction: it calls only
`BlockDevice::read_sectors`, parses bytes, and stores a report. Even a valid
target produces `destructive_install=disabled`. The GPT hardware variant is a
disposable image generated by `xtask`; it is never a physical disk.

## Drivers, input and networking

| Capability | Status | Source / evidence | Limits |
| --- | --- | --- | --- |
| PS/2 keyboard and mouse | GUEST-VERIFIED | existing smoke/interaction suites | fallback only |
| xHCI/USB controller | NOT IMPLEMENTED | — | no USB host-controller initialization |
| USB HID keyboard/mouse | NOT IMPLEMENTED | — | connect/disconnect and HID reports absent |
| virtio-net | GUEST-VERIFIED | existing nettest and desktop use | legacy virtio only |
| Extensible real-NIC interface | PARTIAL | device metadata and existing virtio driver separation | no e1000/realtek/Intel driver |
| Wi-Fi | NOT IMPLEMENTED | — | no firmware or driver |
| Audio | NOT IMPLEMENTED | — | — |
| Graphics | PARTIAL | VGA framebuffer and TigerGlass software compositor | no GPU acceleration or native display-mode setting |
| Generic DMA/resource ownership API | PARTIAL | existing virtio DMA arenas and pinned buffers | not generalized to arbitrary drivers |

## Desktop and system information

| Capability | Status | Source / evidence | Limits |
| --- | --- | --- | --- |
| TigerGlass desktop startup | GUEST-VERIFIED | every hardware variant reaches `kernel: boot complete` and the desktop launch path | visual appearance not reviewed in this phase |
| Processes/System tab | PARTIAL | `crates/tiger-client-apps/src/apps/processes.rs` now shows detected CPUs and PCI count/source | not visually inspected or interaction-tested |
| `/sys/acpi`, `/sys/pci`, `/sys/install`, `/sys/interrupts` | GUEST-VERIFIED | `fs::init` reads each in guest and logs `readable` | no hotplug updates |
| Terminal hardware commands | GUEST-VERIFIED in code path | `acpi`, `lspci`, `install-plan` added to `kernel/src/apps/terminal/commands.rs` | command-level UI not driven in this run |
| Settings persistence, notifications, clipboard | PARTIAL/EXISTING | pre-existing TigerGlass features | unchanged by this phase |
| Application crash containment | PARTIAL | existing fault containment and desktop reaping | kernel/desktop faults remain fatal |

## Security, reliability and multi-user fundamentals

| Capability | Status | Source / evidence | Limits |
| --- | --- | --- | --- |
| Ring 3 isolation | GUEST-VERIFIED | existing fault probes and desktop boot | single address-space model for kernel services |
| Per-user identities and file ownership | NOT IMPLEMENTED | — | `tiger` user is not a kernel-enforced account |
| Permission checks and privileged services | NOT IMPLEMENTED | existing process capabilities are not a user model | no setuid, ACLs or sandbox policy |
| Secure updates/recovery | NOT IMPLEMENTED | — | no signed update or rollback partition |
| Resource-exhaustion handling | PARTIAL | existing low-memory/fault tests | ACPI/PCI errors are bounded, but no device timeout policy |
| Invalid ACPI handling | GUEST-VERIFIED (graceful), HOST-TESTED | malformed parser tests; boot ignores invalid tables | no firmware-injection matrix |
| Invalid PCI handling | PARTIAL | bounded reads and capability walk | no synthetic malformed-config guest fixture |

## Physical-hardware validation

**Status: BLOCKED.** No physical PC was available for this phase. A bootable
image exists, but TigerOS has only been run under QEMU/OVMF. The following are
therefore unverified: real UEFI implementations, physical memory maps, real
ECAM/legacy routing, IOAPIC delivery, SATA/NVMe/USB, graphics modes, and
suspend/resume.

A safe physical test must be non-destructive:

1. Write the image to a removable USB stick from the user's own machine; never
   write to the Windows system disk.
2. Boot the stick in UEFI mode with Secure Boot disabled for the test.
3. Capture the complete serial log (or photograph the panic screen if serial is
   unavailable).
4. Record firmware vendor/version, CPU, chipset, GPU, storage and USB IDs, and
   whether `/sys/acpi` and `/sys/pci` populate.
5. Do not run an installer-plan write path; there is none.

## Remaining fundamentals (next milestones)

1. IOAPIC redirection with MADT interrupt-source overrides, verified on one CPU
   before any SMP work; then LAPIC timer calibration.
2. Per-CPU data, AP startup, IPIs, TLB shootdown and SMP scheduling. Do not claim
   SMP until multiple CPUs boot and pass concurrency tests.
3. xHCI controller bring-up and USB HID, preserving PS/2 fallback.
4. AHCI and NVMe block drivers behind the existing `BlockDevice` abstraction,
   with timeout/reset and flush semantics.
5. A real install target selector, ESP/boot-entry planning, and a separately
   tested destructive phase guarded by explicit confirmation and disposable
   images.
6. Multi-user identities, file ownership, permission enforcement and a
   privilege boundary for services.
7. Physical-hardware test matrix and a signed/recoverable update path.

These are deliberately not marked working. The foundation added in this phase
makes firmware variation visible and keeps every unsupported path explicit.
