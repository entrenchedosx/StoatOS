# StoatOS general-purpose OS capability matrix

StoatOS 3.1.0 is an independent x86-64 operating system, not a Firefox appliance.
This document is the durable capability and evidence record. It distinguishes
what has actually run from what is only designed, and it keeps the QEMU-based
evidence separate from physical-hardware claims.

Status vocabulary:

* **GUEST-VERIFIED** — exercised by a real StoatOS guest on QEMU/OVMF; the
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
cargo test -p stoat-util acpi::
cargo test -p stoat-util disk::
cargo xtask hardware --tcg --mem 512
cargo xtask smp --tcg --mem 512
cargo check -p stoat-kernel
cargo check -p xtask
```

The hardware gate boots the real built image fifteen times:

`cargo xtask smp` is the focused subset: `q35-smp1`, `q35-smp4`, `pc-smp2`,
`q35-ioapic-intx-smp2`, `q35-smp2-user` and `q35-smp4-user`. The full
`hardware` command still runs every variant.

| Variant | Machine | vCPUs exposed | Purpose |
| --- | --- | --- | --- |
| `q35-smp1` | q35 | 1 | ECAM, ACPI baseline |
| `q35-smp4` | q35 | 4 | MADT topology plus real AP startup, per-CPU TSS/stacks, targeted IPIs and TLB-shootdown IPI |
| `q35-smp2-user` | q35 | 2 | four-thread Ring 3 acceptance workload must run on both CPUs |
| `q35-smp4-user` | q35 | 4 | four-thread Ring 3 acceptance workload must use at least three CPUs |
| `pc-smp2` | pc | 2 | legacy PCI configuration fallback |
| `q35-gpt-target` | q35 | 2 | read-only GPT/ESP installation-plan fixture |
| `q35-ioapic-intx` | q35 | 1 | forced virtio-blk INTx through IOAPIC GSI 23/vector `0x60` |
| `q35-ioapic-intx-smp2` | q35 | 2 | same genuine IOAPIC path with both CPUs online; device IRQs remain BSP-owned |
| `q35-ahci-read` | q35 | 1 | disposable SATA disk with fixed sectors; real AHCI IDENTIFY/READ and GPT/ESP reads |
| `q35-nvme-read` | q35 | 1 | disposable NVMe namespace with fixed sectors; admin/I-O queues and real READ |
| `q35-xhci` | q35 | 1 | xHCI reset, rings, two USB ports, Enable Slot and Address Device |
| `q35-usb-hid` | q35 | 1 | PS/2-disabled image; USB descriptors, boot keyboard/mouse, QMP keyboard typing into Terminal, mouse focus/click/wheel, disconnect and reconnect |
| `q35-usb-hid-fs` | q35 | 1 | the same USB HID proof with full-speed (USB 1.1) HID devices |
| `pc-intx-fallback` | pc | 1 | IOAPIC attempt, then verified legacy PIC fallback |

Evidence is retained under `build/validation/hardware/<variant>/serial.log`,
`result.txt` and `summary.txt`. The Phase 3 run passed **10/10 variants**,
including the AHCI, NVMe and xHCI variants. The q35 INTx variants each prove a real
virtio-blk completion arrived through the programmed IOAPIC route, and the pc
variant proves the legacy fallback. See [VALIDATION.md](VALIDATION.md). An older
`pc-ioapic-intx` directory is retained as history and is not part of the
current matrix.

The final Phase 4 run passed **12/12 variants**. The two USB HID variants
each pass **36/36** checks; the baseline xHCI variant passes **25/25**; the
AHCI and NVMe variants each pass **27/27**.

## Phase 5 SMP scheduling evidence (15 November 2026)

The hardware gate now treats a multi-vCPU boot as a real SMP startup test, not
just an ACPI topology observation. `q35-smp4` must report three secondary
processors online, and each one must acknowledge a targeted LAPIC IPI and a
TLB-shootdown IPI. `q35-smp1` must still report zero secondary processors.
The per-CPU TSS is required here: loading the BSP's busy TSS on an AP faults,
so every CPU has its own TSS descriptor, privilege stack, double-fault/NMI/MCE
IST stacks and AP boot stack in the shared GDT. APs switch to the BSP's CR3
before touching dynamically mapped MMIO.

This started as AP startup and IPI infrastructure. Phase 5 now also schedules
real Ring 3 threads on every online CPU: **GUEST-VERIFIED** on QEMU.

* The four-thread `smp-test` program ran on `q35-smp4-user`: every thread
  recorded `cpus=15` (all four logical CPUs), the aggregate result was
  `distinct_cpus=4 mask=15 threads=4`, and all four joins returned status 0.
  Aggregate iterations were 253,755,392–319,299,584 over repeated boots.
* **Scheduling policy is deliberately bring-up safe.** Only the exact trusted
  `/bin/smp-*.elf` acceptance images (and children of an already-unpinned
  acceptance process) run unpinned. Ordinary command-line and window-owning
  applications, their forked children and kernel workers stay on CPU 0 with the
  desktop compositor, because the SMP corruption investigation and shared
  window/driver concurrency audit remain open. This proves real Ring 3
  concurrency but does **not** claim the graphical desktop is SMP-ready.
* The four-thread `smp-mem-test` allocated, wrote, verified and released 600
  private 4-page mappings while running on all four CPUs
  (`distinct_cpus=4 mask=15 rounds=600 errors=0`). It also passed on two vCPUs
  (`distinct_cpus=2 mask=3`). Every worker's data compared correctly after
  reuse, so cross-CPU frame reclamation did not hand a page to a new owner
  while another CPU still had a stale translation.
* The same program on `q35-smp2-user` recorded `distinct_cpus=2 mask=3` with
  157,310,976–168,108,032 iterations. TCG numbers are a concurrency check, not
  a hardware benchmark.
* `cargo xtask smp --tcg --mem 1024` passed **6/6 variants**: 1- and 4-vCPU
  baselines, 2- and 4-vCPU userspace runs, legacy `pc-smp2`, and the q35
  IOAPIC INTx variant. The one-vCPU baselines still reach boot complete.

The scheduler now has per-CPU current tasks, per-CPU idle tasks, one shared
run queue protected by the scheduler lock, per-task owner (`runner`) and
`pinned_cpu` fields, and AP entry through a saved trap frame. APs enable
x87/SSE control-register state before running user code. The BSP's calibrated
PIT broadcasts a reschedule IPI to secondaries, which account local ticks and
preempt on the same four-tick boundary. Process-address-space teardown waits
for a TLB-shootdown acknowledgement from every online AP; an unresponsive AP
makes the teardown leak rather than reclaim frames under a stale translation.
After APs are online, freed frames are quarantined in a fixed 16,384-entry
ring. The BSP timer broadcasts one shootdown when a mapping changed, waits for
every online AP to acknowledge, and only then releases frames queued before
that shootdown; a missing acknowledgement leaves the frames queued. Live
`munmap`, `mprotect` and fixed remaps set the same dirty flag.

Remaining SMP limits are real and are not hidden by the passing workload:

* Live mapping invalidation is bounded but not synchronous: another CPU can
  retain a changed `mprotect` permission until the next timer-driven
  shootdown (at most one tick). Frame reuse is protected by the quarantine,
  but permission tightening does not yet force an immediate IPI from the
  calling syscall. Mid-process mapping changes therefore remain **PARTIAL**.
* System calls execute under the global scheduler lock. This preserves
  correctness but serialises kernel work; it is not a scalable per-CPU
  syscall design.
* Shared-window refcounts, desktop event routing and driver request paths were
  written for one CPU. They have not been audited for concurrent producers, so
  desktop/driver SMP safety is **PARTIAL** even though the desktop boots and
  the SMP workload completes.
* AP preemption uses the BSP timer's IPI, not a calibrated per-CPU LAPIC timer.
  Device interrupts remain BSP-owned. There is no IOMMU.

The `nosmp` command-line option was guest-tested on the same 4-vCPU image: it
released all three APs into a `cli; hlt` loop on StoatOS AP stacks, reported
`3 secondary processor(s) parked in halt`, and still reached
`kernel: boot complete`. This is the safe single-CPU physical diagnostic mode;
it is not the same as Limine leaving APs parked, because StoatOS reclaims
bootloader memory and must give every AP its own live stack first.

## Phase 2 evidence (15 November 2026)

* **Interrupts:** q35 `q35-ioapic-intx` and `q35-ioapic-intx-smp2` both routed
  the real virtio-blk legacy INTx line through GSI 23 to vector `0x60`, executed
  the registered handler, acknowledged the device and logged
  `completion interrupt verified`; the filesystem continued to work.
* **Fallback:** `pc-intx-fallback` attempted the IOAPIC route, failed closed,
  restored the PIIX PIRQ routes and verified the completion through the PIC.
* **Resources:** virtio-blk claimed its PCI function and I/O BAR exclusively,
  reported the claim in `/sys/pci`, and released both through `Claim` drop on
  every probe failure (the hardware gate checks the `pci: released` evidence).
  Its queue arena now uses the explicit `DmaBuffer`.
* **Desktop:** the System tab displays grounded kernel, revision, firmware,
  interrupt, network, memory, PCI, storage and CPU fields. The run12
  productivity capture was inspected: values fit, the scroll hint is visible,
  and longer rows are reachable with Up/Down/PgUp/PgDn/Home/End.
* **Scheduling:** the UX suite passed 135/135 on repeated independent boots;
  the retained 2.3.2 investigation (`docs/BOOT_SELFTEST.md`) explains the old
  intermittent `userspace: verified` timeout as host timer coalescing and a
  too-small fairness sample, not scheduler starvation. The revised criterion
  still fails a worker preempted zero times and still catches a >2x imbalance
  once eight samples exist.

## Phase 3 evidence (15 November 2026)

All evidence below is QEMU 11.1/OVMF with TCG on Windows 11. It is guest and
host evidence, **not physical-hardware validation**.

* **Common block layer:** virtio-blk, AHCI and NVMe register their units and run
  the same bounded read validator/inspector. `/sys/block` is guest-readable.
* **AHCI:** `q35-ahci-read` initializes the ICH9 controller, resets port 0,
  issues ATA IDENTIFY and READ DMA EXT, and returns the fixed markers at LBA 0
  and LBA 34. Three repeated reads match; out-of-range and unaligned requests
  are rejected; the GPT fixture yields one ESP. The variant passes 27/27 checks.
* **NVMe:** `q35-nvme-read` resets and enables the controller, creates one admin
  and one I/O queue pair, identifies namespace 1 and returns the fixed markers
  through PRP1 reads. Repeated reads do not reset the controller; invalid and
  unaligned requests are rejected; GPT/ESP discovery passes. The variant passes
  27/27 checks.
* **xHCI:** in the Phase 3 run, `q35-xhci` reset the controller, started command
  and event rings, reset two connected USB ports, then completed Enable Slot and
  Address Device for the keyboard (24/24). That run stopped before HID transfers.
  Phase 4 supersedes it with the full control-transfer and input evidence below.
* **Safety:** both storage drivers are read-only. The fixtures are disposable
  raw images. No test target is a host block device, and there is no write,
  flush, format, sanitize or firmware command in either driver.
* **Matrix:** `cargo xtask hardware --tcg --mem 512` passed **10/10 variants**.

## Phase 4 evidence (15 November 2026)

All evidence is QEMU 11.1/OVMF with TCG on Windows 11. It is guest and host
evidence, **not physical-hardware validation**.

* **Control transfers:** `q35-usb-hid` reads the 18-byte device descriptor,
  the configuration header and full configuration, and the HID report
  descriptor through real EP0 SETUP/DATA/STATUS TRBs. The keyboard reports
  63 report-descriptor bytes and the mouse 52. The log records the real vendor
  `0627`, product `0001`, HID interface class/subclass/protocol `3/1/1` for the
  keyboard and `3/1/2` for the mouse, endpoint `0x81`, max packet 8/4 and
  interval 7/7 (full-speed variant: 8/10). Short or malformed descriptors are
  bounded and rejected; a short IN copy cannot expose stale DMA.
* **Keyboard:** the boot-keyboard decoder handles modifiers, Caps/Num Lock,
  key releases, multiple keys, rollover and duplicate reports, and emits the
  existing `stoat_input` key events. QMP routes real USB key events to the
  keyboard bound to `video0`. Typing `help` executes in the native Terminal;
  typing `open about` launches the Ring 3 About application; Shift is observed
  in the report modifiers.
* **Mouse:** real relative reports move the StoatGlass pointer, change focus,
  deliver ButtonDown/ButtonUp and Scroll. The test logs `Move x=740 y=460`,
  `ButtonDown(Left)`/`ButtonUp(Left)` at `(760,460)`, `Scroll(1)`, and a WM
  focus change. No PS/2 path is present in the `usb-input-test` image.
* **Hotplug:** QMP removes the USB mouse; the driver releases held input,
  disables the slot and removes the device. Re-attaching it resets the new
  port, re-reads the descriptors, configures the endpoint and resumes reports
  (port 7, slot 2 in the retained run).
* **Desktop:** the About panel shows `USB input: xHCI ready, 2 HID device(s):
  keyboard ready, mouse ready`. The retained screenshot
  `build/validation/hardware/q35-usb-hid/desktop-usb.png` was visually
  inspected. The client About window height was corrected from 470 to 500 so
  the row is visible without scrolling.
* **Storage reliability:** the read-only AHCI and NVMe paths still pass 27/27
  each with repeated sectors, invalid/unaligned rejection, GPT/ESP discovery
  and no write command. Timeout injection is only available for virtio-blk
  (`disk-fault`, 151/151); AHCI/NVMe controller timeout recovery remains a
  documented limitation, not a claimed feature. Both drivers remain read-only.

## Boot, firmware and platform

| Capability | Status | Source / evidence | Limits |
| --- | --- | --- | --- |
| UEFI boot through Limine | GUEST-VERIFIED | existing image path; all hardware variants logged a boot and desktop | QEMU/OVMF only; physical UEFI is BLOCKED |
| BIOS/legacy boot | NOT IMPLEMENTED | no BIOS stage in the image | — |
| Firmware memory map validation | GUEST-VERIFIED | existing boot validation; hardware boots pass | physical firmware variants unverified |
| RSDP discovery and validation | GUEST-VERIFIED | `kernel/src/acpi.rs`; `acpi: ACPI rev 2 XSDT...` in all variants | only the bootloader-provided RSDP is tried |
| RSDT/XSDT and SDT checksums | GUEST-VERIFIED, HOST-TESTED | `crates/stoat-util/src/acpi.rs`; malformed/truncated tests | no AML interpreter |
| FADT/FACP parsing and S5 | PARTIAL | existing S5 power-off plus expanded FADT parse | no general power management, sleep states or GPE handling |
| MADT processor/APIC topology | GUEST-VERIFIED | `kernel/src/acpi.rs`; 4 enabled CPUs observed, 3 secondaries started, and Ring 3 threads ran on all 4 on `q35-smp4-user` | physical firmware unverified |
| MADT interrupt-source overrides | PARTIAL | parsed and exposed in `/sys/acpi`; IOAPIC routes accept explicit polarity/trigger flags | no ACPI `_PRT` interpreter and no generic per-device override lookup yet |
| MCFG/ECAM discovery | GUEST-VERIFIED | `q35` logs a segment 0 ECAM range; `pc` logs legacy fallback | only the selected first range is probed; arbitrary segments untested |
| HPET discovery | GUEST-VERIFIED, HOST-TESTED | HPET present in the q35/pc logs; parser unit test | not programmed as a timer |
| ACPI AML interpretation | NOT IMPLEMENTED | — | AML namespace, GPE, thermal, battery, fan and power management are absent |

## PCI/PCIe and device discovery

| Capability | Status | Source / evidence | Limits |
| --- | --- | --- | --- |
| ECAM configuration-space access | GUEST-VERIFIED | `kernel/src/pci.rs`; q35 logs ECAM segment 0 | bus windows are mapped one 1 MiB window at a time |
| Legacy CF8/CFC fallback | GUEST-VERIFIED | `pc-smp2` logs legacy configuration space | only bus 0 is reached when firmware provides no ECAM |
| Bus/device/function/vendor/device/class enumeration | GUEST-VERIFIED | 8 devices enumerated on both q35 and pc, including real virtio/VGA/ICH9 IDs | no hotplug or rescan |
| BAR decoding and validation | GUEST-VERIFIED | `/sys/pci` shows I/O, 32-bit and 64-bit BARs; claims validate type, zero base and bounds before use | BARs are read, not assigned; no address-window arbitration |
| MSI/MSI-X capability discovery | GUEST-VERIFIED | capability walk in `kernel/src/pci.rs`; vectors reported where present | generic MSI/MSI-X allocation and masking are not implemented; virtio-blk keeps a hand-bound MSI-X entry |
| PCI bridge secondary-bus scanning | PARTIAL | bounded queue and type-1 bridge detection in `pci.rs` | QEMU variants have no populated root port to exercise this end to end |
| Device registry and exclusive ownership | GUEST-VERIFIED | boot-time `Registry`; `Claim` RAII in `kernel/src/pci.rs` rejects a second device/BAR claim, reports owners in `/sys/pci` and rolls back failed probes | no hotplug/unplug lifecycle and no generic driver-match registry |
| Malformed PCI metadata handling | PARTIAL | bounded capability loop and safe defaults; ACPI/disk malformed fixtures are host-tested | no synthetic PCI configuration-space fault injector yet |
| `/sys/pci` exposure | GUEST-VERIFIED | `kernel/src/fs.rs` reads `/sys/pci` in the guest and logs its size | snapshot only, not a live hotplug view |

## Interrupts, timers and SMP foundations

| Capability | Status | Source / evidence | Limits |
| --- | --- | --- | --- |
| Local APIC virtual wire for the PIC | GUEST-VERIFIED | existing `kernel/src/arch/apic.rs`; all desktop boots | legacy PIC remains the interrupt source |
| IOAPIC identification | GUEST-VERIFIED | `arch::apic::init_ioapics`; MADT IOAPIC ID/address/GSI base and redirection count | only one IOAPIC is exercised by the current QEMU configurations |
| IOAPIC redirection, vector allocation and cleanup | GUEST-VERIFIED | `arch::apic.rs`/`arch::interrupts.rs`; vectors `0x60..=0x7f`, per-route mask/unmask, GSI translation, LAPIC destination, bounded dispatch and accounting; q35 INTx variants | device routing is still BSP-owned; no ACPI `_PRT`; test-only PCI INTx route selection |
| Genuine device interrupt through IOAPIC | GUEST-VERIFIED | virtio-blk legacy INTx on q35 GSI 23/vector `0x60`; serial logs `route gsi=23`, `completion interrupt: INTx IRQ 11 through IOAPIC GSI 23 vector 0x60`, `completion interrupt verified (1 so far)`, then the device continues serving the filesystem | QEMU q35 only; physical routing unverified |
| Legacy PIC fallback and handover | GUEST-VERIFIED | `pc-intx-fallback`: IOAPIC attempts do not deliver, driver restores PIRQ routes and verifies the completion through the PIC | fallback is deliberately selected when IOAPIC verification fails; no simultaneous PIC/IOAPIC delivery |
| LAPIC timer and timer calibration | NOT IMPLEMENTED | PIT/TSC clock remains authoritative | — |
| MSI-X | PARTIAL | existing virtio-blk MSI-X path | hand-programmed vector for one driver; no generic allocator |
| Generic IRQ registration/ownership/cleanup | PARTIAL | dynamic IOAPIC vector allocator plus legacy PIC registration; release masks the GSI and clears the vector; accounting in `/sys/interrupts` | no shared-IRQ chains and no per-device IRQ capability object |
| AP startup and online handshake | GUEST-VERIFIED | `kernel/src/arch/smp.rs`; Limine MP protocol, BSP CR3 handover, per-CPU TSS/IST stacks, `q35-smp4` reports 3/3 secondaries online | startup timeout falls back without aborting boot; no physical-hardware run |
| Per-CPU state | GUEST-VERIFIED | per-CPU current task, idle task, APIC identity, online state, GDT/TSS/IST and boot stacks, FPU/SSE enablement, tick/ping/TLB counters in `CPUS[8]` | one shared run queue; no per-CPU run queues or work stealing |
| Interprocessor interrupts | GUEST-VERIFIED | vectors `0x82`/`0x83`/`0x84`; targeted ping, TLB-shootdown and broadcast reschedule IPIs acknowledge on every online AP | bounded wait; an unresponsive AP causes teardown to defer reclamation rather than recover the CPU |
| Cross-CPU TLB shootdown | PARTIAL | `smp::shootdown` publishes a page and waits for acknowledgement; process teardown uses a full-address-space barrier before freeing page tables, and defers reclamation if an AP misses the bound | not yet synchronous on every live `mmap`/`munmap`/`mprotect`; no per-page shootdown batching |
| Multicore scheduling | GUEST-VERIFIED (acceptance workload), PARTIAL (general policy) | `kernel/src/process.rs`; `smp-test` ran four CPU-bound Ring 3 threads with `distinct_cpus=4` on `q35-smp4-user` and `distinct_cpus=2` on `q35-smp2-user`; `cargo xtask smp` passes 6/6 | only the trusted SMP acceptance binaries are unpinned; ordinary processes, forks and kernel workers remain on CPU 0 until the SMP corruption investigation and GUI/driver concurrency audit are complete; one global run queue and global syscall lock; no native-hardware benchmark |
| Safe deferred work | PARTIAL | existing kernel threads and filesystem worker | no generalized workqueue API |

## Storage, installation and data safety

| Capability | Status | Source / evidence | Limits |
| --- | --- | --- | --- |
| virtio-blk read/write/flush | GUEST-VERIFIED | existing persistent `/home`; hardware boots mount it | legacy transport only |
| Common block-device registry and bounded read interface | GUEST-VERIFIED | `kernel/src/drivers/block.rs`; `/sys/block`; the same `inspect_head`/`validate_read` code ran against virtio-blk, AHCI and NVMe | metadata only; no user-visible raw block-device API or mounts of foreign filesystems |
| AHCI read-only driver | GUEST-VERIFIED | `kernel/src/drivers/ahci.rs`; q35 ICH9 port reset, ATA IDENTIFY, command list/FIS/PRDT, READ DMA EXT; `q35-ahci-read` reads fixed sectors 0 and 34, repeats three times and rejects invalid/unaligned reads | polling completion, one SATA port, 512-byte logical sectors, no writes, no interrupt path, not mounted |
| NVMe read-only driver | GUEST-VERIFIED | `kernel/src/drivers/nvme.rs`; controller reset/CSTS, admin and I/O queue creation, Identify Controller/Namespace, PRP1 reads; `q35-nvme-read` verifies fixed sectors 0 and 34, repeats and rejects invalid/unaligned reads | polling completion, one namespace, 512-byte LBAs, no PRP lists, writes, flush, format or firmware operations |
| AHCI/NVMe partition discovery | GUEST-VERIFIED | both fixtures carry a valid protective MBR + GPT/ESP; `/sys/install` and logs report `partition_table=gpt esp_partitions=1` through `installer::inspect_read_only` | read-only; no foreign filesystem is mounted or written |
| AHCI/NVMe interrupt completion | NOT IMPLEMENTED | drivers use bounded polling; the virtio-blk path remains the verified interrupt storage path | no MSI/MSI-X queue binding for these controllers |
| USB mass storage | NOT IMPLEMENTED | — | no USB storage class or block driver |
| MBR parsing | GUEST-VERIFIED, HOST-TESTED | `crates/stoat-util/src/disk.rs`; bounded host tests | read-only |
| GPT parsing and validation | GUEST-VERIFIED, HOST-TESTED | `q35-gpt-target` sees one GPT/ESP; header/entry CRC tests | primary table only; backup fallback not implemented |
| Installation target discovery | PARTIAL | `/sys/install` reports the attached STOATDATA device, capacity, table and partitions | currently the boot's persistent-home device; no arbitrary target picker |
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
| PS/2 keyboard and mouse | GUEST-VERIFIED | existing smoke/interaction suites | preserved; USB input coexists through the same `stoat_input` queue |
| xHCI controller foundation | GUEST-VERIFIED | `kernel/src/drivers/xhci.rs`; reset, command/event rings, ERST/DCBAAP, port reset, Enable Slot and Address Device; `q35-xhci` passes 25/25 | polled completion; no xHCI interrupt/MSI path |
| USB HID keyboard/mouse | GUEST-VERIFIED | `q35-usb-hid` and `q35-usb-hid-fs` pass 36/36: real control transfers, descriptors, configuration, interrupt-IN rings, boot reports, StoatGlass/Terminal delivery, disconnect/reconnect | boot protocol only; no report-ID/report-protocol parsing beyond the boot layout, no hubs, no isochronous or composite interfaces |
| virtio-net | GUEST-VERIFIED | existing nettest and desktop use | legacy virtio only |
| Extensible real-NIC interface | PARTIAL | device metadata and existing virtio driver separation | no e1000/realtek/Intel driver |
| Wi-Fi | NOT IMPLEMENTED | — | no firmware or driver |
| Audio | PARTIAL | AC'97 output, mixer, mute and a 48 kHz stereo tone gate; the browser plays WAVE PCM | no compressed codecs, capture, HDA or USB audio |
| Graphics | PARTIAL | VGA framebuffer and StoatGlass software compositor | no GPU acceleration or native display-mode setting |
| Generic DMA/resource ownership API | PARTIAL | `kernel/src/drivers/dma.rs`: contiguous, page-aligned allocation, explicit 32-bit legacy bound, ownership/lifetime and leak-on-failed-reset; virtio-blk, AHCI, NVMe and xHCI use it for their queue/command arenas | no IOMMU isolation, no arbitrary device constraints, no generic mapping/synchronization API |

## Desktop and system information

| Capability | Status | Source / evidence | Limits |
| --- | --- | --- | --- |
| StoatGlass desktop startup | GUEST-VERIFIED | every hardware variant reaches `kernel: boot complete`; smoke, UX and productivity runs show the desktop | physical graphics modes unverified |
| Processes/System tab | GUEST-VERIFIED (visual at Phase 4) | shows kernel version/revision, uptime, boot firmware, interrupts, network, total/available RAM, PCI count, storage, detected/online CPUs, `scheduler active`, processor model and per-CPU scheduling ticks from live `/sys/cpu`; the Phase 3 storage row calls `block_summary()`, the Phase 4 USB row calls `usb_summary()`, and the Phase 5 `CPUs`/`CPU ticks` rows read `smp::summary()`/`tick_summary()`; Phase 5 UI text compiles but was not re-captured visually | no invented utilisation percentage; longer rows require scrolling at the 800 px test size |
| `/sys/acpi`, `/sys/pci`, `/sys/install`, `/sys/interrupts`, `/sys/net`, `/sys/block`, `/sys/usb`, `/sys/storage` | GUEST-VERIFIED | `fs::init` reads each in guest and logs `readable`; `/sys/block` lists controller, unit, capacity and read-only state; `/sys/usb` reports the controller BDF, ports, slots, vendor/product, interface/class, endpoint, driver and per-device status; `/sys/storage` includes controller probe/DMA policy | `/sys/usb` is regenerated from the live controller; no generic sysfs attribute API |
| Terminal hardware commands | GUEST-VERIFIED in code path | `acpi`, `lspci`, `install-plan` added to `kernel/src/apps/terminal/commands.rs` | command-level UI not driven in this run |
| Settings persistence, notifications, clipboard | PARTIAL/EXISTING | pre-existing StoatGlass features | unchanged by this phase |
| Application crash containment | PARTIAL | existing fault containment and desktop reaping | kernel/desktop faults remain fatal |

## Security, reliability and multi-user fundamentals

| Capability | Status | Source / evidence | Limits |
| --- | --- | --- | --- |
| Ring 3 isolation | GUEST-VERIFIED | existing fault probes and desktop boot | single address-space model for kernel services |
| Per-user identities and file ownership | NOT IMPLEMENTED | — | `stoat` user is not a kernel-enforced account |
| Permission checks and privileged services | NOT IMPLEMENTED | existing process capabilities are not a user model | no setuid, ACLs or sandbox policy |
| Secure updates/recovery | NOT IMPLEMENTED | — | no signed update or rollback partition |
| Resource-exhaustion handling | PARTIAL | existing low-memory/fault tests; failed virtio-blk probe releases claims and DMA; reset timeout leaks the arena rather than allowing DMA into freed memory | no generic device timeout policy across drivers |
| Invalid ACPI handling | GUEST-VERIFIED (graceful), HOST-TESTED | malformed parser tests; boot ignores invalid tables | no firmware-injection matrix |
| Invalid PCI handling | PARTIAL | bounded reads and capability walk | no synthetic malformed-config guest fixture |

## Physical-hardware validation

**Status: BLOCKED.** No physical PC was available for this phase. A bootable
image exists (`build/stoatos-release.img`, 66 MiB, built from the final tree),
but StoatOS has only been run under QEMU/OVMF. The following are therefore
unverified: real UEFI implementations, physical memory maps, real ECAM/legacy
routing, IOAPIC delivery, SATA/NVMe/USB, graphics modes, and suspend/resume.
Guest IOAPIC delivery on QEMU is **not** physical evidence.

A safe physical test must be non-destructive:

0. Boot the single-CPU diagnostic entry first: copy the Limine entry and add
   `cmdline: nosmp`. The kernel leaves all APs parked and uses the verified BSP
   path. Only try automatic AP startup after that boot is stable.
1. Write the image to a removable USB stick from the user's own machine; never
   write to the Windows system disk.
2. Boot the stick in UEFI mode with Secure Boot disabled for the test.
3. Capture the complete serial log (or photograph the panic screen if serial is
   unavailable).
4. Record firmware vendor/version, CPU, chipset, GPU, storage and USB IDs, and
   whether `/sys/acpi` and `/sys/pci` populate.
5. Do not run an installer-plan write path; there is none.

## Remaining fundamentals (next milestones)

1. Make TLB shootdown synchronous for every live user mapping change, add
   per-page target sets and deferred frame release, then add per-CPU LAPIC
   timers or a calibrated clock event so secondaries do not depend on the BSP
   broadcast. Add an ACPI `_PRT` interpreter so arbitrary physical PCI INTx
   lines are routed without the QEMU-specific test swizzle.
2. Audit shared desktop surfaces, file-descriptor tables, block/USB/network
   queues and the filesystem for concurrent producers, and replace the global
   syscall serialisation with per-subsystem locking where measurements justify
   it.
3. A generic MSI/MSI-X allocator with per-device masking, and shared-IRQ
   registration. Preserve the verified legacy PIC fallback.
4. AHCI/NVMe writes, flush and interrupt completion; mount only understood
   filesystems read-only until a safe write path exists.
5. A real install target selector, ESP/boot-entry planning, and a separately
   tested destructive phase guarded by explicit confirmation and disposable
   images.
6. Multi-user identities, file ownership, permission enforcement and a
   privilege boundary for services.
7. Physical-hardware test matrix (including the `nosmp` diagnostic entry) and a
   signed/recoverable update path.

These are deliberately not marked working. The foundation added in this phase
makes firmware variation visible and keeps every unsupported path explicit.
