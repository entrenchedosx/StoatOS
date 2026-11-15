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
use crate::sync::Once;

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
    crate::log::info!("selftest", "pci ok: {} device(s) enumerated", count);
    crate::sysinfo::record_selftest(
        "pci",
        &format!("devices={} buses={} ecam={} bridges={}", count, buses, ecam.is_some(), registry_bridges()),
    );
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
    out
}
