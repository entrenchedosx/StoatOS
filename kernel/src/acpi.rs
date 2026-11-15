//! ACPI discovery and the small amount of AML needed to power the machine off.
//!
//! The byte-level parsers live in `tiger_util::acpi` and are host-tested. This
//! module supplies firmware bytes from the direct map only after checking that
//! every page of a table is actually mapped. It discovers the tables once at
//! boot, records the interrupt and PCIe topology, and keeps the power-off path
//! independent of the discovery cache.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use tiger_util::acpi::{
    Fadt, McfgEntry, SDT_HEADER_LEN, find_s5, madt_entries, parse_fadt, parse_hpet, parse_madt_header, parse_madt_interrupt_override,
    parse_madt_io_apic, parse_madt_local_apic, parse_madt_local_apic_address_override, parse_madt_x2apic, parse_mcfg, parse_rsdp,
    parse_sdt_header, parse_sdt_prefix, read_u32, read_u64,
};

use crate::boot;
use crate::memory::{self, paging};
use crate::sync::Once;
use x86_64::VirtAddr;

/// Everything needed to enter S5.
#[derive(Debug, Clone, Copy)]
pub struct PowerOff {
    pub pm1a_control: u16,
    pub pm1b_control: Option<u16>,
    pub slp_typ_a: u16,
    pub slp_typ_b: u16,
}

#[derive(Debug, Clone, Copy)]
pub struct TableInfo {
    pub signature: [u8; 4],
    pub length: u32,
    pub physical: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct LocalApicInfo {
    pub processor_id: u32,
    pub apic_id: u32,
    pub enabled: bool,
    pub online_capable: bool,
    pub x2apic: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct IoApicInfo {
    pub id: u8,
    pub address: u32,
    pub gsi_base: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct InterruptOverride {
    pub bus: u8,
    pub source: u8,
    pub gsi: u32,
    pub flags: u16,
}

#[derive(Debug, Clone)]
pub struct MadtInfo {
    pub local_apic_address: u64,
    pub flags: u32,
    pub local_apics: Vec<LocalApicInfo>,
    pub io_apics: Vec<IoApicInfo>,
    pub overrides: Vec<InterruptOverride>,
}

#[derive(Debug, Clone, Copy)]
pub struct McfgRange {
    pub base: u64,
    pub segment: u16,
    pub start_bus: u8,
    pub end_bus: u8,
}

impl From<McfgEntry> for McfgRange {
    fn from(entry: McfgEntry) -> Self {
        Self { base: entry.base, segment: entry.segment, start_bus: entry.start_bus, end_bus: entry.end_bus }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct HpetInfo {
    pub base: u64,
    pub number: u8,
    pub minimum_tick: u16,
}

#[derive(Debug, Clone)]
pub struct Platform {
    pub revision: u8,
    /// Virtual address of the RSDP (the bootloader's HHDM address).
    pub rsdp_virtual: u64,
    /// Physical address of the RSDP, when it can be derived from the HHDM.
    pub rsdp_physical: Option<u64>,
    pub uses_xsdt: bool,
    pub tables: Vec<TableInfo>,
    pub fadt: Option<Fadt>,
    pub madt: Option<MadtInfo>,
    pub mcfg: Vec<McfgRange>,
    pub hpet: Option<HpetInfo>,
}

impl Platform {
    fn empty() -> Self {
        Self {
            revision: 0,
            rsdp_virtual: 0,
            rsdp_physical: None,
            uses_xsdt: false,
            tables: Vec::new(),
            fadt: None,
            madt: None,
            mcfg: Vec::new(),
            hpet: None,
        }
    }

    /// Number of processors described as enabled by the MADT. This is a
    /// firmware count, not a claim that TigerOS has brought those CPUs online.
    pub fn enabled_processors(&self) -> usize {
        self.madt.as_ref().map_or(0, |m| m.local_apics.iter().filter(|cpu| cpu.enabled).count())
    }

    pub fn processor_count(&self) -> usize {
        self.madt.as_ref().map_or(0, |m| m.local_apics.len())
    }

    pub fn ecam_range(&self) -> Option<McfgRange> {
        self.mcfg.iter().copied().find(|r| r.segment == 0).or_else(|| self.mcfg.first().copied())
    }
}

static PLATFORM: Once<Platform> = Once::new();

/// Reads a physical region through the HHDM after checking the mapping.
///
/// The check matters: a malformed SDT length must not make the kernel defer a
/// page fault until a random access. ACPI tables are immutable firmware memory;
/// this module never writes them.
fn physical_slice(phys: u64, len: usize) -> Option<&'static [u8]> {
    if len == 0 {
        return None;
    }
    let virt = memory::hhdm_offset().checked_add(phys)?;
    let start = VirtAddr::new(virt);
    if !paging::is_mapped_range(start, len) {
        return None;
    }
    // SAFETY: every page in the range is mapped by the kernel direct map, the
    // caller has bounded `len` to an ACPI table length, and firmware memory is
    // not mutated by the kernel.
    Some(unsafe { core::slice::from_raw_parts(start.as_ptr::<u8>(), len) })
}

/// Reads an SDT and validates its full checksum. The prefix is read first so a
/// corrupted length cannot cause an arbitrary-length read.
fn table(phys: u64) -> Option<&'static [u8]> {
    let prefix = physical_slice(phys, SDT_HEADER_LEN)?;
    let header = parse_sdt_prefix(prefix)?;
    let length = header.length as usize;
    let whole = physical_slice(phys, length)?;
    parse_sdt_header(whole)?;
    Some(whole)
}

fn signed_table(phys: u64, signature: &[u8; 4]) -> Option<&'static [u8]> {
    let table = table(phys)?;
    (&table[0..4] == signature).then_some(table)
}

fn rsdp_bytes() -> Option<(&'static [u8], u64)> {
    let virtual_address = boot::info().rsdp?;
    let start = VirtAddr::new(virtual_address);
    let len = if paging::is_mapped_range(start, 36) {
        36
    } else if paging::is_mapped_range(start, 20) {
        20
    } else {
        return None;
    };
    // SAFETY: the mapped range was checked immediately above.
    let bytes = unsafe { core::slice::from_raw_parts(start.as_ptr::<u8>(), len) };
    Some((bytes, virtual_address))
}

fn parse_madt(table: &[u8]) -> Option<MadtInfo> {
    let header = parse_madt_header(table)?;
    let mut local_apics = Vec::new();
    let mut io_apics = Vec::new();
    let mut overrides = Vec::new();
    let mut local_apic_address = u64::from(header.local_apic_address);
    for entry in madt_entries(table)? {
        if let Some(cpu) = parse_madt_local_apic(&entry) {
            local_apics.push(LocalApicInfo {
                processor_id: u32::from(cpu.processor_id),
                apic_id: u32::from(cpu.apic_id),
                enabled: cpu.flags & 1 != 0,
                online_capable: cpu.flags & 2 != 0,
                x2apic: false,
            });
        } else if let Some(cpu) = parse_madt_x2apic(&entry) {
            local_apics.push(LocalApicInfo {
                processor_id: cpu.processor_id,
                apic_id: cpu.x2apic_id,
                enabled: cpu.flags & 1 != 0,
                online_capable: cpu.flags & 2 != 0,
                x2apic: true,
            });
        } else if let Some(io) = parse_madt_io_apic(&entry) {
            io_apics.push(IoApicInfo { id: io.id, address: io.address, gsi_base: io.gsi_base });
        } else if let Some(iso) = parse_madt_interrupt_override(&entry) {
            overrides.push(InterruptOverride { bus: iso.bus, source: iso.source, gsi: iso.gsi, flags: iso.flags });
        } else if let Some(override_address) = parse_madt_local_apic_address_override(&entry)
            && override_address.address != 0
        {
            local_apic_address = override_address.address;
        }
    }
    Some(MadtInfo { local_apic_address, flags: header.flags, local_apics, io_apics, overrides })
}

/// Discovers the firmware tables. Called once, after paging is active.
fn discover() -> Platform {
    let Some((rsdp_bytes, rsdp_virtual)) = rsdp_bytes() else {
        crate::log::warn!("acpi", "no mapped ACPI RSDP");
        return Platform::empty();
    };
    let Some(rsdp) = parse_rsdp(rsdp_bytes) else {
        crate::log::warn!("acpi", "the ACPI RSDP failed signature/checksum/length validation");
        return Platform::empty();
    };
    let rsdp_physical = rsdp_virtual.checked_sub(memory::hhdm_offset());
    let (root_phys, root_signature, entry_size, uses_xsdt) =
        if rsdp.xsdt != 0 { (rsdp.xsdt, *b"XSDT", 8, true) } else { (u64::from(rsdp.rsdt), *b"RSDT", 4, false) };
    let Some(root) = signed_table(root_phys, &root_signature) else {
        crate::log::warn!("acpi", "the {} root table is missing or invalid", core::str::from_utf8(&root_signature).unwrap_or("ACPI"));
        return Platform::empty();
    };
    let body = &root[SDT_HEADER_LEN..];
    if body.len() % entry_size != 0 {
        crate::log::warn!("acpi", "the {} entry list is truncated", core::str::from_utf8(&root_signature).unwrap_or("ACPI"));
        return Platform::empty();
    }

    let mut platform = Platform {
        revision: rsdp.revision,
        rsdp_virtual,
        rsdp_physical,
        uses_xsdt,
        tables: Vec::new(),
        fadt: None,
        madt: None,
        mcfg: Vec::new(),
        hpet: None,
    };
    for entry in body.chunks_exact(entry_size) {
        let Some(phys) = (if entry_size == 8 { read_u64(entry, 0) } else { read_u32(entry, 0).map(u64::from) }) else {
            continue;
        };
        if phys == 0 {
            continue;
        }
        let Some(table) = table(phys) else {
            crate::log::warn!("acpi", "ignoring an invalid table at {phys:#x}");
            continue;
        };
        let Some(header) = parse_sdt_header(table) else {
            continue;
        };
        if platform.tables.len() < 64 {
            platform.tables.push(TableInfo { signature: header.signature, length: header.length, physical: phys });
        }
        match &header.signature {
            b"FACP" => {
                if let Some(fadt) = parse_fadt(table) {
                    platform.fadt = Some(fadt);
                }
            }
            b"APIC" => {
                if let Some(madt) = parse_madt(table) {
                    platform.madt = Some(madt);
                } else {
                    crate::log::warn!("acpi", "MADT at {phys:#x} has invalid entries");
                }
            }
            b"MCFG" => {
                if let Some(mcfg) = parse_mcfg(table) {
                    if mcfg.truncated() {
                        crate::log::warn!(
                            "acpi",
                            "MCFG has more than {} ECAM ranges; extra ranges ignored",
                            tiger_util::acpi::MAX_MCFG_ENTRIES
                        );
                    }
                    platform.mcfg.extend(mcfg.entries().iter().copied().map(McfgRange::from));
                } else {
                    crate::log::warn!("acpi", "MCFG at {phys:#x} is malformed");
                }
            }
            b"HPET" => {
                if let Some(hpet) = parse_hpet(table) {
                    platform.hpet = Some(HpetInfo { base: hpet.base, number: hpet.number, minimum_tick: hpet.minimum_tick });
                }
            }
            _ => {}
        }
    }
    platform
}

/// Publishes the platform description. Does not panic on missing or malformed
/// firmware; a machine without ACPI still reaches the desktop and PCI falls
/// back to legacy configuration space.
pub fn init() {
    if PLATFORM.get().is_some() {
        return;
    }
    let platform = discover();
    let valid = platform.tables.len();
    if let Err(value) = PLATFORM.set(platform) {
        drop(value);
        return;
    }
    let Some(platform) = PLATFORM.get() else { return };
    if valid == 0 {
        crate::log::warn!("acpi", "no usable ACPI system description tables");
        return;
    }
    let madt = platform.madt.as_ref();
    let processors = madt.map_or(0, |m| m.local_apics.iter().filter(|cpu| cpu.enabled).count());
    let io_apics = madt.map_or(0, |m| m.io_apics.len());
    crate::log::info!(
        "acpi",
        "ACPI rev {} {}: {} table(s), {} enabled CPU(s), {} IOAPIC(s), {} ECAM range(s), HPET {}",
        platform.revision,
        if platform.uses_xsdt { "XSDT" } else { "RSDT" },
        valid,
        processors,
        io_apics,
        platform.mcfg.len(),
        platform.hpet.is_some()
    );
    crate::log::info!("selftest", "acpi ok: RSDP and firmware tables validated");
    crate::sysinfo::record_selftest(
        "acpi",
        &format!(
            "RSDP rev={} root={} tables={} cpus={} ioapics={} mcfg={} hpet={}",
            platform.revision,
            if platform.uses_xsdt { "XSDT" } else { "RSDT" },
            valid,
            processors,
            io_apics,
            platform.mcfg.len(),
            platform.hpet.is_some()
        ),
    );
}

pub fn platform() -> Option<&'static Platform> {
    PLATFORM.get()
}

fn signature_text(signature: &[u8; 4]) -> String {
    let text: String = signature.iter().map(|byte| if byte.is_ascii_graphic() { char::from(*byte) } else { '?' }).collect();
    format!("{text:4}")
}

/// Human-readable discovery report for `/sys/acpi` and the hardware gate.
pub fn report_text() -> String {
    let Some(platform) = platform() else {
        return String::from("ACPI: not initialised\n");
    };
    if platform.tables.is_empty() {
        return String::from("ACPI: unavailable or no valid tables\n");
    }
    let mut out = format!(
        "revision={}\nroot={}\nrsdp_virtual={:#x}\nrsdp_physical={}\ntables={}\n",
        platform.revision,
        if platform.uses_xsdt { "XSDT" } else { "RSDT" },
        platform.rsdp_virtual,
        platform.rsdp_physical.map_or(String::from("unknown"), |value| format!("{value:#x}")),
        platform.tables.len()
    );
    for entry in &platform.tables {
        out.push_str(&format!("table={} length={} physical={:#x}\n", signature_text(&entry.signature), entry.length, entry.physical));
    }
    if let Some(madt) = &platform.madt {
        out.push_str(&format!(
            "madt.local_apic={:#x}\nmadt.flags={:#x}\nmadt.cpus={}\nmadt.enabled={}\nmadt.ioapics={}\nmadt.overrides={}\n",
            madt.local_apic_address,
            madt.flags,
            platform.processor_count(),
            platform.enabled_processors(),
            madt.io_apics.len(),
            madt.overrides.len()
        ));
        for cpu in &madt.local_apics {
            out.push_str(&format!(
                "cpu processor={} apic={} enabled={} online_capable={} x2apic={}\n",
                cpu.processor_id, cpu.apic_id, cpu.enabled, cpu.online_capable, cpu.x2apic
            ));
        }
        for io in &madt.io_apics {
            out.push_str(&format!("ioapic id={} address={:#x} gsi_base={}\n", io.id, io.address, io.gsi_base));
        }
        for iso in &madt.overrides {
            out.push_str(&format!("irq_override bus={} source={} gsi={} flags={:#x}\n", iso.bus, iso.source, iso.gsi, iso.flags));
        }
    } else {
        out.push_str("madt=absent\n");
    }
    if platform.mcfg.is_empty() {
        out.push_str("mcfg=absent\n");
    } else {
        for entry in &platform.mcfg {
            out.push_str(&format!("mcfg segment={} bus={}-{} base={:#x}\n", entry.segment, entry.start_bus, entry.end_bus, entry.base));
        }
    }
    if let Some(hpet) = platform.hpet {
        out.push_str(&format!("hpet base={:#x} number={} minimum_tick={}\n", hpet.base, hpet.number, hpet.minimum_tick));
    } else {
        out.push_str("hpet=absent\n");
    }
    out
}

/// Finds a table by signature through the XSDT/RSDT. Used by the S5 path.
fn find_table(signature: &[u8; 4]) -> Option<&'static [u8]> {
    let (rsdp_bytes, _) = rsdp_bytes()?;
    let rsdp = parse_rsdp(rsdp_bytes)?;
    let (root_phys, entry_size, root_signature) =
        if rsdp.xsdt != 0 { (rsdp.xsdt, 8, *b"XSDT") } else { (u64::from(rsdp.rsdt), 4, *b"RSDT") };
    let root = signed_table(root_phys, &root_signature)?;
    root[SDT_HEADER_LEN..].chunks_exact(entry_size).find_map(|entry| {
        let phys = if entry_size == 8 { read_u64(entry, 0)? } else { u64::from(read_u32(entry, 0)?) };
        signed_table(phys, signature)
    })
}

/// Reads the firmware tables and works out how to power off.
pub fn power_off_info() -> Option<PowerOff> {
    let fadt = parse_fadt(find_table(b"FACP")?)?;
    let dsdt = signed_table(fadt.dsdt, b"DSDT")?;
    let (slp_typ_a, slp_typ_b) = find_s5(dsdt)?;
    Some(PowerOff {
        pm1a_control: u16::try_from(fadt.pm1a_control).ok().filter(|p| *p != 0)?,
        pm1b_control: u16::try_from(fadt.pm1b_control).ok().filter(|p| *p != 0),
        slp_typ_a,
        slp_typ_b,
    })
}
