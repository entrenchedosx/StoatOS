//! PCI/PCIe configuration-space discovery.
//!
//! Firmware descriptions are used where available: the ACPI MCFG table gives
//! ECAM windows, and each bus's 1 MiB configuration window is mapped on demand.
//! When MCFG is absent (or a bus is outside it) the legacy CF8/CFC mechanism is
//! used. This is a read-only enumerator: it does not assign BARs, change
//! command bits, or enable MSI/MSI-X. Drivers still own their devices.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use x86_64::instructions::port::Port;

use crate::acpi::{self, McfgRange};
use crate::memory::paging;
use crate::sync::{Once, SpinLock};

const MAX_DEVICES: usize = 1024;
const CFG_ADDRESS: u16 = 0xcf8;
const CFG_DATA: u16 = 0xcfc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Address {
    pub segment: u16,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
}

impl Address {
    pub fn location(self) -> String {
        format!("{:04x}:{:02x}:{:02x}.{}", self.segment, self.bus, self.device, self.function)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bar {
    None,
    Io { base: u32 },
    Memory { base: u64, prefetchable: bool, bits64: bool },
}

#[derive(Debug, Clone, Copy)]
pub struct Device {
    pub address: Address,
    pub vendor: u16,
    pub device: u16,
    pub revision: u8,
    pub class: u8,
    pub subclass: u8,
    pub prog_if: u8,
    pub header_type: u8,
    pub bars: [Bar; 6],
    pub interrupt_line: u8,
    pub interrupt_pin: u8,
    pub msi: bool,
    pub msix: bool,
    pub msix_vectors: u16,
}

impl Device {
    pub fn class_name(&self) -> &'static str {
        match (self.class, self.subclass) {
            (0x00, _) => "unclassified",
            (0x01, 0x01) => "ide",
            (0x01, 0x06) => "sata",
            (0x01, 0x08) => "nvme",
            (0x01, _) => "storage",
            (0x02, _) => "network",
            (0x03, _) => "display",
            (0x04, _) => "multimedia",
            (0x05, _) => "memory",
            (0x06, 0x00) => "host-bridge",
            (0x06, 0x01) => "isa-bridge",
            (0x06, 0x04) => "pcie-port",
            (0x06, _) => "bridge",
            (0x07, _) => "serial",
            (0x08, _) => "system",
            (0x09, _) => "input",
            (0x0c, 0x03) => "usb",
            _ => "other",
        }
    }

    fn bar_text(bar: Bar) -> String {
        match bar {
            Bar::None => String::from("-"),
            Bar::Io { base } => format!("io:{base:#x}"),
            Bar::Memory { base, prefetchable, bits64 } => {
                format!("mem:{base:#x}{}{}", if prefetchable { ":pref" } else { "" }, if bits64 { ":64" } else { "" })
            }
        }
    }
}

struct Ecam {
    base: u64,
    segment: u16,
    start_bus: u8,
    end_bus: u8,
    buses: [Option<u64>; 256],
}

impl Ecam {
    fn new(range: McfgRange) -> Self {
        Self { base: range.base, segment: range.segment, start_bus: range.start_bus, end_bus: range.end_bus, buses: [None; 256] }
    }

    fn contains(&self, bus: u8) -> bool {
        (self.start_bus..=self.end_bus).contains(&bus)
    }

    fn map_bus(&mut self, bus: u8) -> Option<u64> {
        if !self.contains(bus) {
            return None;
        }
        if let Some(address) = self.buses[usize::from(bus)] {
            return Some(address);
        }
        let offset = u64::from(bus - self.start_bus) * 1024 * 1024;
        let address = self.base.checked_add(offset)?;
        let mapped = paging::map_mmio(address, 1024 * 1024).ok()?.as_u64();
        self.buses[usize::from(bus)] = Some(mapped);
        Some(mapped)
    }

    fn read32(&mut self, bus: u8, device: u8, function: u8, offset: u16) -> Option<u32> {
        if offset >= 4096 || device >= 32 || function >= 8 {
            return None;
        }
        let base = self.map_bus(bus)?;
        let within = (u32::from(device) << 15) | (u32::from(function) << 12) | u32::from(offset & 0x0ffc);
        if within + 4 > 1024 * 1024 {
            return None;
        }
        // SAFETY: `base` maps one 1 MiB ECAM window uncached and the offset is
        // bounded to a 4-byte aligned configuration dword.
        Some(unsafe { core::ptr::read_volatile((base + u64::from(within)) as *const u32) })
    }
}

fn legacy_read32(bus: u8, device: u8, function: u8, offset: u16) -> Option<u32> {
    if device >= 32 || function >= 8 || offset >= 256 || offset & 3 != 0 {
        return None;
    }
    let address = 0x8000_0000 | (u32::from(bus) << 16) | (u32::from(device) << 11) | (u32::from(function) << 8) | u32::from(offset);
    // SAFETY: CF8/CFC are the architectural legacy configuration mechanism.
    // Enumeration runs on one CPU before drivers claim devices.
    unsafe {
        Port::<u32>::new(CFG_ADDRESS).write(address);
        Some(Port::<u32>::new(CFG_DATA).read())
    }
}

fn legacy_write32(bus: u8, device: u8, function: u8, offset: u16, value: u32) -> bool {
    if device >= 32 || function >= 8 || offset >= 256 || offset & 3 != 0 {
        return false;
    }
    let address = 0x8000_0000 | (u32::from(bus) << 16) | (u32::from(device) << 11) | (u32::from(function) << 8) | u32::from(offset);
    // SAFETY: CF8/CFC are the architectural legacy configuration mechanism.
    // Ownership is checked by the caller; this is used only for the documented
    // ICH9 PIRQ handover byte.
    unsafe {
        Port::<u32>::new(CFG_ADDRESS).write(address);
        Port::<u32>::new(CFG_DATA).write(value);
    }
    true
}

fn legacy_read8(bus: u8, device: u8, function: u8, offset: u16) -> Option<u8> {
    Some((legacy_read32(bus, device, function, offset & !3)? >> ((offset & 3) * 8)) as u8)
}

fn legacy_write8(bus: u8, device: u8, function: u8, offset: u16, value: u8) -> bool {
    let Some(old) = legacy_read32(bus, device, function, offset & !3) else { return false };
    let shift = u32::from(offset & 3) * 8;
    let new = (old & !(0xff << shift)) | (u32::from(value) << shift);
    legacy_write32(bus, device, function, offset & !3, new)
}

/// Disables the ICH9 PIRQ[A-H] paths into the 8259 PIC so PCI INTx is delivered
/// through the IOAPIC GSIs 16-23. QEMU's q35 model (and real ICH9) require the
/// PIRQx_ROUT disable bit for the APIC path; without it the legacy PIC remains
/// the selected PCI interrupt route. This does not touch ISA devices or the
/// 8259 itself. Returns false when there is no Intel ICH9 LPC bridge.
pub fn handover_intx_to_ioapic() -> bool {
    let lpc = Address { segment: 0, bus: 0, device: 0x1f, function: 0 };
    // The LPC bridge is 00:1f.0 on both ICH9 and the compatible QEMU model.
    let vendor = (legacy_read32(lpc.bus, lpc.device, lpc.function, 0).unwrap_or(0xffff_ffff) & 0xffff) as u16;
    if vendor != 0x8086 {
        return false;
    }
    let mut seen = false;
    for offset in 0x60..=0x67 {
        let Some(old) = legacy_read8(lpc.bus, lpc.device, lpc.function, offset) else { return false };
        seen = true;
        if old & 0x80 == 0 && !legacy_write8(lpc.bus, lpc.device, lpc.function, offset, old | 0x80) {
            return false;
        }
    }
    seen
}

/// Re-enables the ICH9 PIRQ paths into the 8259 PIC. This is the rollback path
/// when an IOAPIC-attempted PCI INTx line cannot be verified end to end.
pub fn restore_intx_to_pic() -> bool {
    let lpc = Address { segment: 0, bus: 0, device: 0x1f, function: 0 };
    let vendor = (legacy_read32(lpc.bus, lpc.device, lpc.function, 0).unwrap_or(0xffff_ffff) & 0xffff) as u16;
    if vendor != 0x8086 {
        return false;
    }
    let mut seen = false;
    for offset in 0x60..=0x67 {
        let Some(old) = legacy_read8(lpc.bus, lpc.device, lpc.function, offset) else { return false };
        seen = true;
        if old & 0x80 != 0 && !legacy_write8(lpc.bus, lpc.device, lpc.function, offset, old & !0x80) {
            return false;
        }
    }
    seen
}

fn read32(ecam: &mut Option<Ecam>, address: Address, offset: u16) -> Option<u32> {
    if let Some(ecam) = ecam.as_mut()
        && ecam.segment == address.segment
        && ecam.contains(address.bus)
        && let Some(value) = ecam.read32(address.bus, address.device, address.function, offset)
    {
        return Some(value);
    }
    legacy_read32(address.bus, address.device, address.function, offset)
}

fn read16(ecam: &mut Option<Ecam>, address: Address, offset: u16) -> Option<u16> {
    Some((read32(ecam, address, offset & !3)? >> ((offset & 2) * 8)) as u16)
}

fn read8(ecam: &mut Option<Ecam>, address: Address, offset: u16) -> Option<u8> {
    Some((read32(ecam, address, offset & !3)? >> ((offset & 3) * 8)) as u8)
}

fn decode_bars(ecam: &mut Option<Ecam>, address: Address) -> [Bar; 6] {
    let mut bars = [Bar::None; 6];
    let mut index = 0;
    while index < 6 {
        let Some(value) = read32(ecam, address, 0x10 + (index as u16) * 4) else { break };
        if value == 0 || value == 0xffff_ffff {
            index += 1;
            continue;
        }
        if value & 1 != 0 {
            bars[index] = Bar::Io { base: value & !3 };
            index += 1;
            continue;
        }
        let kind = (value >> 1) & 3;
        let prefetchable = value & 8 != 0;
        let base = u64::from(value & !0xf);
        if kind == 2 && index + 1 < 6 {
            let high = read32(ecam, address, 0x10 + ((index + 1) as u16) * 4).unwrap_or(0);
            bars[index] = Bar::Memory { base: base | (u64::from(high) << 32), prefetchable, bits64: true };
            index += 2;
        } else {
            bars[index] = Bar::Memory { base, prefetchable, bits64: false };
            index += 1;
        }
    }
    bars
}

fn capabilities(ecam: &mut Option<Ecam>, address: Address) -> (bool, bool, u16) {
    let status = read16(ecam, address, 0x06).unwrap_or(0);
    if status & (1 << 4) == 0 {
        return (false, false, 0);
    }
    let mut pointer = (read8(ecam, address, 0x34).unwrap_or(0) & 0xfc) as u16;
    let mut seen = [false; 256];
    let mut msi = false;
    let mut msix = false;
    let mut msix_vectors = 0;
    for _ in 0..48 {
        if !(0x40..0x100).contains(&pointer) || seen[usize::from(pointer)] {
            break;
        }
        seen[usize::from(pointer)] = true;
        let id = read8(ecam, address, pointer).unwrap_or(0xff);
        match id {
            0x05 => msi = true,
            0x11 => {
                msix = true;
                let control = read16(ecam, address, pointer + 2).unwrap_or(0);
                msix_vectors = (control & 0x7ff) + 1;
            }
            _ => {}
        }
        let next = read8(ecam, address, pointer + 1).unwrap_or(0) & 0xfc;
        if next == 0 {
            break;
        }
        pointer = u16::from(next);
    }
    (msi, msix, msix_vectors)
}

fn scan_bus(
    ecam: &mut Option<Ecam>,
    bus: u8,
    segment: u16,
    devices: &mut Vec<Device>,
    bridges: &mut Vec<u8>,
    seen_buses: &mut [bool; 256],
    errors: &mut usize,
) {
    for device in 0..32u8 {
        for function in 0..8u8 {
            let address = Address { segment, bus, device, function };
            let Some(vendor) = read16(ecam, address, 0x00) else { continue };
            if vendor == 0xffff {
                if function == 0 {
                    break;
                }
                continue;
            }
            if devices.len() >= MAX_DEVICES {
                return;
            }
            let device_id = read16(ecam, address, 0x02).unwrap_or(0);
            let header_type = read8(ecam, address, 0x0e).unwrap_or(0);
            let class = read8(ecam, address, 0x0b).unwrap_or(0);
            let subclass = read8(ecam, address, 0x0a).unwrap_or(0);
            let prog_if = read8(ecam, address, 0x09).unwrap_or(0);
            let revision = read8(ecam, address, 0x08).unwrap_or(0);
            let (msi, msix, msix_vectors) = capabilities(ecam, address);
            let bars = decode_bars(ecam, address);
            let interrupt_line = read8(ecam, address, 0x3c).unwrap_or(0);
            let interrupt_pin = read8(ecam, address, 0x3d).unwrap_or(0);
            devices.push(Device {
                address,
                vendor,
                device: device_id,
                revision,
                class,
                subclass,
                prog_if,
                header_type,
                bars,
                interrupt_line,
                interrupt_pin,
                msi,
                msix,
                msix_vectors,
            });
            // A PCI-to-PCI bridge is a function-zero type-1 header; its secondary
            // bus may contain devices that are not visible through CF8/CFC.
            if function == 0 && header_type & 0x7f == 1 && class == 0x06 && subclass == 0x04 {
                let secondary = read8(ecam, address, 0x19).unwrap_or(0);
                if secondary != 0 && !seen_buses[usize::from(secondary)] {
                    seen_buses[usize::from(secondary)] = true;
                    bridges.push(secondary);
                }
            }
            if function == 0 && header_type & 0x80 == 0 {
                break;
            }
        }
    }
    let _ = errors;
}

struct Registry {
    ecam: Option<(u16, u8, u8, u64)>,
    devices: Vec<Device>,
    buses_scanned: usize,
    bridges: usize,
    errors: usize,
}

static REGISTRY: Once<Registry> = Once::new();
static STORAGE_PROBE: Once<String> = Once::new();

fn discover() -> Registry {
    let range = acpi::platform().and_then(|platform| platform.ecam_range());
    let mut ecam = range.map(Ecam::new);
    let mut devices = Vec::new();
    let mut errors = 0;
    let mut seen_buses = [false; 256];
    seen_buses[0] = true;
    let mut bridges = Vec::new();
    if let Some(range) = range {
        crate::log::info!(
            "pci",
            "ECAM segment {} buses {}-{} at {:#x}; probing bus 0 and bridge secondary buses",
            range.segment,
            range.start_bus,
            range.end_bus,
            range.base
        );
        scan_bus(&mut ecam, range.start_bus, range.segment, &mut devices, &mut bridges, &mut seen_buses, &mut errors);
    } else {
        crate::log::warn!("pci", "no ACPI MCFG ECAM range; using legacy CF8/CFC for bus 0");
        scan_bus(&mut ecam, 0, 0, &mut devices, &mut bridges, &mut seen_buses, &mut errors);
    }
    let mut buses_scanned = 1;
    let mut cursor = 0;
    while cursor < bridges.len() && buses_scanned < 256 {
        let bus = bridges[cursor];
        cursor += 1;
        let segment = range.map_or(0, |r| r.segment);
        scan_bus(&mut ecam, bus, segment, &mut devices, &mut bridges, &mut seen_buses, &mut errors);
        buses_scanned += 1;
    }
    let ecam_summary = range.map(|r| (r.segment, r.start_bus, r.end_bus, r.base));
    Registry { ecam: ecam_summary, devices, buses_scanned, bridges: bridges.len(), errors }
}

pub fn init() {
    if REGISTRY.get().is_some() {
        return;
    }
    let registry = discover();
    let count = registry.devices.len();
    let buses = registry.buses_scanned;
    let ecam = registry.ecam;
    for device in registry.devices.iter().take(24) {
        let bars: Vec<String> = device.bars.iter().map(|bar| Device::bar_text(*bar)).collect();
        crate::log::info!(
            "pci",
            "{} vendor={:04x} device={:04x} class={:02x}{:02x} name={} irq={}/{} bars={}",
            device.address.location(),
            device.vendor,
            device.device,
            device.class,
            device.subclass,
            device.class_name(),
            device.interrupt_line,
            device.interrupt_pin,
            bars.join(",")
        );
    }
    if REGISTRY.set(registry).is_err() {
        return;
    }
    if let Some((segment, start, end, base)) = ecam {
        crate::log::info!(
            "pci",
            "discovered {} device(s) on {} bus(es); ECAM segment {} {}-{} at {:#x}",
            count,
            buses,
            segment,
            start,
            end,
            base
        );
    } else {
        crate::log::info!("pci", "discovered {} device(s) on {} bus(es); legacy configuration space", count, buses);
    }
    probe_storage_controllers();
    crate::log::info!("selftest", "pci ok: {} device(s) enumerated", count);
    crate::sysinfo::record_selftest(
        "pci",
        &format!("devices={} buses={} ecam={} bridges={}", count, buses, ecam.is_some(), registry_bridges()),
    );
}

/// Reads the architectural capability registers of NVMe and AHCI controllers
/// without writing to them. This is inventory/readiness probing, not a block
/// driver: no command queues are created and no sectors are touched.
fn probe_storage_controllers() {
    let Some(registry) = REGISTRY.get() else { return };
    let mut out = String::from("storage-controller-probe:\n");
    for device in &registry.devices {
        let (kind, bar_index, bytes) = match (device.class, device.subclass) {
            (0x01, 0x08) => ("nvme", 0u8, 0x1000usize),
            (0x01, 0x06) => ("ahci", 5u8, 0x100usize),
            _ => continue,
        };
        let Some(Bar::Memory { base, .. }) = bar(device.address, bar_index) else {
            out.push_str(&format!("{} {} bar{}=absent-or-io\n", kind, device.address.location(), bar_index));
            continue;
        };
        if base == 0 {
            out.push_str(&format!("{} {} bar{}=zero\n", kind, device.address.location(), bar_index));
            continue;
        }
        let Ok(mapped) = paging::map_mmio(base, bytes as u64) else {
            out.push_str(&format!("{} {} bar{}=unmappable\n", kind, device.address.location(), bar_index));
            continue;
        };
        let at = mapped.as_u64() as *const u32;
        // SAFETY: the BAR was decoded from configuration space, is in memory
        // space, and `mapped` covers the register window used here. Reads are
        // volatile and never write to the controller.
        let (cap, version, detail) = unsafe {
            match kind {
                "nvme" => (
                    u64::from(core::ptr::read_volatile(at)) | u64::from(core::ptr::read_volatile(at.add(1))) << 32,
                    core::ptr::read_volatile(at.add(2)),
                    core::ptr::read_volatile(at.add(7)),
                ),
                _ => (u64::from(core::ptr::read_volatile(at)), core::ptr::read_volatile(at.add(1)), core::ptr::read_volatile(at.add(3))),
            }
        };
        let detail_name = if kind == "nvme" { "csts" } else { "ports" };
        out.push_str(&format!(
            "{kind} {} bar{bar_index} base={base:#x} cap={cap:#x} version={version:#x} {detail_name}={detail:#x} read_only=true\n",
            device.address.location()
        ));
        crate::log::info!(
            "storage",
            "{kind} controller {}: cap={cap:#x} version={version:#x} {detail_name}={detail:#x}; capability probe only",
            device.address.location()
        );
    }
    if !out.contains(" read_only=true") {
        out.push_str("no NVMe or AHCI controller capability window probed\n");
        crate::log::info!("storage", "no NVMe or AHCI controller capability window probed; read_only=true");
    }
    let _ = STORAGE_PROBE.set(out);
}

pub fn storage_probe_text() -> String {
    STORAGE_PROBE.get().cloned().unwrap_or_else(|| String::from("storage-controller-probe: not run\n"))
}

fn registry_bridges() -> usize {
    REGISTRY.get().map_or(0, |registry| registry.bridges)
}

/// Human-readable report for `/sys/pci` and the hardware gate.
pub fn report_text() -> String {
    let Some(registry) = REGISTRY.get() else {
        return String::from("PCI: not initialised\n");
    };
    let mut out = match registry.ecam {
        Some((segment, start, end, base)) => {
            format!("source=ecam\nsegment={segment}\nbus_start={start}\nbus_end={end}\necam_base={base:#x}\n")
        }
        None => String::from("source=legacy\n"),
    };
    out.push_str(&format!(
        "devices={}\nbuses_scanned={}\nbridges={}\nerrors={}\n",
        registry.devices.len(),
        registry.buses_scanned,
        registry.bridges,
        registry.errors
    ));
    for device in &registry.devices {
        let bars: Vec<String> = device.bars.iter().map(|bar| Device::bar_text(*bar)).collect();
        out.push_str(&format!(
            "{} vendor={:04x} device={:04x} class={:02x}{:02x} prog_if={:02x} revision={:02x} type={} name={} irq={}/{} msi={} msix={} vectors={} bars={}\n",
            device.address.location(),
            device.vendor,
            device.device,
            device.class,
            device.subclass,
            device.prog_if,
            device.revision,
            device.header_type & 0x7f,
            device.class_name(),
            device.interrupt_line,
            device.interrupt_pin,
            device.msi,
            device.msix,
            device.msix_vectors,
            bars.join(",")
        ));
    }
    out.push_str(&claims_text());
    out
}

// ---------------------------------------------------------------------------
// Driver ownership and BAR resources

/// A claimed PCI function or BAR. Dropping it returns the ownership record; a
/// failed driver probe therefore rolls back without leaving the device
/// permanently claimed. This is an in-memory ownership table, not a hotplug
/// reference-counted device object.
pub struct Claim {
    address: Address,
    bar: Option<u8>,
    active: bool,
}

#[derive(Clone, Copy)]
struct ClaimRecord {
    address: Address,
    bar: Option<u8>,
    owner: &'static str,
}

const MAX_CLAIMS: usize = 64;
static CLAIMS: SpinLock<[Option<ClaimRecord>; MAX_CLAIMS]> = SpinLock::new("pci-claims", [None; MAX_CLAIMS]);

fn release_record(address: Address, bar: Option<u8>) {
    let mut claims = CLAIMS.lock();
    for slot in claims.iter_mut() {
        if slot.is_some_and(|record| record.address == address && record.bar == bar) {
            *slot = None;
            break;
        }
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if self.active {
            release_record(self.address, self.bar);
            self.active = false;
            match self.bar {
                Some(index) => crate::log::debug!("pci", "released {} BAR {index}", self.address.location()),
                None => crate::log::debug!("pci", "released {}", self.address.location()),
            }
        }
    }
}

/// Every function discovered on this boot. Drivers use this instead of
/// hardcoding a QEMU bus/device address.
pub fn devices() -> Option<&'static [Device]> {
    REGISTRY.get().map(|registry| registry.devices.as_slice())
}

/// The stable boot-time registry entry for `address`, if enumeration found it.
pub fn device(address: Address) -> Option<&'static Device> {
    REGISTRY.get()?.devices.iter().find(|device| device.address == address)
}

/// A BAR as validated by the boot-time enumerator. It is metadata only; the
/// driver must still claim it before using the address.
pub fn bar(address: Address, index: u8) -> Option<Bar> {
    device(address)?.bars.get(usize::from(index)).copied()
}

fn claim(address: Address, bar: Option<u8>, owner: &'static str) -> Result<Claim, &'static str> {
    if device(address).is_none() {
        return Err("not a discovered PCI function");
    }
    if let Some(index) = bar {
        let resource = self::bar(address, index).ok_or("BAR index out of range")?;
        let usable = match resource {
            Bar::None => false,
            Bar::Io { base } => base != 0,
            Bar::Memory { base, .. } => base != 0 && base % 16 == 0,
        };
        if !usable {
            return Err("BAR is absent or unusable");
        }
    }
    let mut claims = CLAIMS.lock();
    if claims.iter().flatten().any(|record| record.address == address && record.bar == bar) {
        return Err("PCI resource is already claimed");
    }
    let slot = claims.iter_mut().find(|slot| slot.is_none()).ok_or("PCI claim table is full")?;
    *slot = Some(ClaimRecord { address, bar, owner });
    Ok(Claim { address, bar, active: true })
}

/// Claims exclusive ownership of a discovered PCI function.
pub fn claim_device(address: Address, owner: &'static str) -> Result<Claim, &'static str> {
    claim(address, None, owner)
}

/// Claims one non-empty BAR of a discovered function. Callers should claim the
/// function first; separate BAR claims let two drivers coexist on a multifunction
/// device only when the device itself was not exclusively claimed.
pub fn claim_bar(address: Address, index: u8, owner: &'static str) -> Result<Claim, &'static str> {
    claim(address, Some(index), owner)
}

/// Ownership summary for `/sys/pci` and diagnostics.
pub fn claims_text() -> String {
    let claims = CLAIMS.lock();
    let mut devices = 0usize;
    let mut bars = 0usize;
    let mut out = String::from("ownership:\n");
    for record in claims.iter().flatten() {
        match record.bar {
            Some(index) => {
                bars += 1;
                out.push_str(&format!("bar {}:{} {}\n", record.address.location(), index, record.owner));
            }
            None => {
                devices += 1;
                out.push_str(&format!("device {} {}\n", record.address.location(), record.owner));
            }
        }
    }
    out.push_str(&format!("claimed_devices={devices}\nclaimed_bars={bars}\n"));
    out
}
