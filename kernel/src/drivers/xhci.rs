//! Bounded xHCI controller foundation.
//!
//! This module performs a real controller reset, sets up the command ring,
//! event ring and device-context base array, resets connected ports, enables a
//! device slot and issues Address Device with an EP0 context. It deliberately
//! does **not** claim USB HID support: descriptor/control transfers and HID
//! report decoding are not implemented yet, so no keyboard or mouse events are
//! synthesised from this controller.
//!
//! All structures are in one owned, contiguous, page-aligned DMA arena below
//! 4 GiB. The controller is polled with wall-clock bounds; it is not added to
//! the interrupt path in this stage.

use alloc::format;
use alloc::string::String;
use core::ptr::{read_volatile, write_volatile};

use crate::drivers::dma::DmaBuffer;
use crate::pci::{self, Bar, Claim as PciClaim};
use crate::sync::SpinLock;

const BAR_BYTES: u64 = 0x4000;
const DMA_CMD_RING: usize = 0x0000;
const DMA_EVENT_RING: usize = 0x1000;
const DMA_ERST: usize = 0x2000;
const DMA_DCBAAP: usize = 0x3000;
const DMA_INPUT: usize = 0x4000;
const DMA_DEVICE: usize = 0x5000;
const DMA_EP0_RING: usize = 0x6000;
const DMA_PAGES: usize = 8;

const USBCMD_RS: u32 = 1;
const USBCMD_HCRST: u32 = 1 << 1;
const USBSTS_HCHALTED: u32 = 1;
const USBSTS_CNR: u32 = 1 << 11;

const PORTSC_CCS: u32 = 1 << 0;
const PORTSC_PED: u32 = 1 << 1;
const PORTSC_PR: u32 = 1 << 4;
const PORTSC_PP: u32 = 1 << 9;
const PORTSC_PLS: u32 = 0xf << 5;
const PORTSC_SPEED: u32 = 0xf << 10;
const PORTSC_CSC: u32 = 1 << 17;
const PORTSC_PRC: u32 = 1 << 21;

const TRB_TYPE_ENABLE_SLOT: u32 = 9;
const TRB_TYPE_ADDRESS_DEVICE: u32 = 11;
const TRB_TYPE_COMMAND_COMPLETION: u32 = 33;

struct Controller {
    base: u64,
    operational: u64,
    runtime: u64,
    doorbell: u64,
    max_slots: u8,
    max_ports: u8,
    dma: DmaBuffer,
    command_cycle: bool,
    command_index: usize,
    event_cycle: bool,
    event_index: usize,
    _device_claim: PciClaim,
    _bar_claim: PciClaim,
}

static CONTROLLER: SpinLock<Option<Controller>> = SpinLock::new("xhci", None);

fn cfg_read32(bus: u8, slot: u8, function: u8, offset: u8) -> u32 {
    let address = 0x8000_0000 | (u32::from(bus) << 16) | (u32::from(slot) << 11) | (u32::from(function) << 8) | u32::from(offset & !3);
    // SAFETY: standard PCI configuration address for the claimed function.
    unsafe {
        Port::<u32>::new(0xcf8).write(address);
        Port::<u32>::new(0xcfc).read()
    }
}

fn cfg_write32(bus: u8, slot: u8, function: u8, offset: u8, value: u32) {
    let address = 0x8000_0000 | (u32::from(bus) << 16) | (u32::from(slot) << 11) | (u32::from(function) << 8) | u32::from(offset & !3);
    // SAFETY: CF8/CFC are the architectural PCI configuration mechanism; the
    // controller has already been discovered and exclusively claimed.
    unsafe {
        Port::<u32>::new(0xcf8).write(address);
        Port::<u32>::new(0xcfc).write(value);
    }
}

use x86_64::instructions::port::Port;

impl Controller {
    fn read32(&self, absolute: u64) -> u32 {
        // SAFETY: `absolute` is an offset into the mapped xHCI BAR selected by
        // the caller from documented capability/operational/runtime windows.
        unsafe { read_volatile((self.base + absolute) as *const u32) }
    }

    fn write32(&self, absolute: u64, value: u32) {
        // SAFETY: as above; only documented xHCI registers are written.
        unsafe { write_volatile((self.base + absolute) as *mut u32, value) }
    }

    fn write64(&self, absolute: u64, value: u64) {
        self.write32(absolute, value as u32);
        self.write32(absolute + 4, (value >> 32) as u32);
    }

    fn port_offset(&self, port: u8) -> u64 {
        self.operational + 0x400 + u64::from(port - 1) * 0x10
    }

    fn portsc(&self, port: u8) -> u32 {
        self.read32(self.port_offset(port))
    }

    fn write_portsc(&self, port: u8, value: u32) {
        self.write32(self.port_offset(port), value);
    }

    fn wait_halted(&self, halted: bool, timeout_ms: u64) -> bool {
        let mut deadline = crate::time::Deadline::after_ms(timeout_ms);
        loop {
            if (self.read32(self.operational + 0x04) & USBSTS_HCHALTED != 0) == halted {
                return true;
            }
            if deadline.expired() {
                return false;
            }
            core::hint::spin_loop();
        }
    }

    fn reset(&mut self) -> Result<(), ()> {
        self.write32(self.operational, 0);
        if !self.wait_halted(true, 1_000) {
            return Err(());
        }
        self.write32(self.operational, USBCMD_HCRST);
        let mut deadline = crate::time::Deadline::after_ms(2_000);
        while self.read32(self.operational) & USBCMD_HCRST != 0 {
            if deadline.expired() {
                return Err(());
            }
            core::hint::spin_loop();
        }
        let mut deadline = crate::time::Deadline::after_ms(2_000);
        while self.read32(self.operational + 0x04) & USBSTS_CNR != 0 {
            if deadline.expired() {
                return Err(());
            }
            core::hint::spin_loop();
        }
        if !self.wait_halted(true, 1_000) {
            return Err(());
        }
        // Enable all implemented device slots and one interrupter's event ring.
        self.write32(self.operational + 0x38, u32::from(self.max_slots));
        let dcbaap = self.dma.physical().as_u64() + DMA_DCBAAP as u64;
        self.write64(self.operational + 0x30, dcbaap);
        let command_ring = self.dma.physical().as_u64() + DMA_CMD_RING as u64;
        self.write64(self.operational + 0x18, command_ring | 1);
        let erst = self.dma.physical().as_u64() + DMA_ERST as u64;
        let event_ring = self.dma.physical().as_u64() + DMA_EVENT_RING as u64;
        self.write32(self.runtime + 0x28, 1);
        self.write64(self.runtime + 0x30, erst);
        self.write64(self.runtime + 0x38, event_ring);
        // Clear any stale interrupt status; completion is polled.
        self.write32(self.runtime + 0x20, 1);
        self.write32(self.operational, USBCMD_RS);
        if !self.wait_halted(false, 2_000) {
            return Err(());
        }
        Ok(())
    }

    fn event(&mut self, timeout_ms: u64) -> Option<[u32; 4]> {
        let event_ring = self.dma.physical().as_u64() + DMA_EVENT_RING as u64;
        let mut deadline = crate::time::Deadline::after_ms(timeout_ms);
        loop {
            let at = self.dma.ptr(DMA_EVENT_RING + self.event_index * 16);
            // SAFETY: the event ring segment is owned by this driver and the
            // index is bounded to its 64 entries.
            let event = unsafe {
                [
                    read_volatile(at.cast::<u32>()),
                    read_volatile(at.add(4).cast::<u32>()),
                    read_volatile(at.add(8).cast::<u32>()),
                    read_volatile(at.add(12).cast::<u32>()),
                ]
            };
            if (event[3] & 1 != 0) == self.event_cycle {
                self.event_index += 1;
                if self.event_index == 64 {
                    self.event_index = 0;
                    self.event_cycle = !self.event_cycle;
                }
                // ERDP points at the next event and clears EHB after the
                // consumed entry.
                self.write64(self.runtime + 0x38, event_ring + (self.event_index * 16) as u64);
                return Some(event);
            }
            if deadline.expired() {
                return None;
            }
            core::hint::spin_loop();
        }
    }

    fn command(&mut self, dwords: [u32; 4]) -> Option<[u32; 4]> {
        let at = self.dma.ptr(DMA_CMD_RING + self.command_index * 16);
        let mut dwords = dwords;
        dwords[3] = (dwords[3] & !1) | u32::from(self.command_cycle);
        // SAFETY: the command ring slot is owned by this driver and the index
        // is within the 256-entry segment.
        unsafe {
            for (index, value) in dwords.iter().enumerate() {
                write_volatile(at.add(index * 4).cast::<u32>(), *value);
            }
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        self.command_index += 1;
        if self.command_index == 256 {
            self.command_index = 0;
            self.command_cycle = !self.command_cycle;
        }
        self.write32(self.doorbell, 0);
        let mut deadline = crate::time::Deadline::after_ms(2_000);
        loop {
            let event = self.event(500)?;
            let kind = (event[3] >> 10) & 0x3f;
            if kind == TRB_TYPE_COMMAND_COMPLETION {
                return Some(event);
            }
            if deadline.expired() {
                return None;
            }
        }
    }

    fn enable_slot(&mut self) -> Option<u8> {
        let event = self.command([0, 0, 0, TRB_TYPE_ENABLE_SLOT << 10])?;
        let code = event[2] >> 24;
        let slot = (event[3] >> 24) as u8;
        if code != 1 || slot == 0 {
            crate::log::warn!("xhci", "Enable Slot failed: completion={code} slot={slot}");
            return None;
        }
        Some(slot)
    }

    fn address_device(&mut self, slot: u8, speed: u8, port: u8) -> bool {
        let input = self.dma.physical().as_u64() + DMA_INPUT as u64;
        let transfer = self.dma.physical().as_u64() + DMA_EP0_RING as u64;
        let device = self.dma.physical().as_u64() + DMA_DEVICE as u64;
        // SAFETY: input/device/EP0 areas are owned by this driver. Input control
        // context: A0 (slot) and A1 (EP0), then slot and EP0 contexts.
        unsafe {
            core::ptr::write_bytes(self.dma.ptr(DMA_INPUT), 0, 4096);
            core::ptr::write_bytes(self.dma.ptr(DMA_DEVICE), 0, 4096);
            core::ptr::write_bytes(self.dma.ptr(DMA_EP0_RING), 0, 4096);
            // Input control context: drop flags at DW0, add flags at DW1.
            // A0 adds the slot context, A1 adds the EP0 context.
            write_volatile(self.dma.ptr(DMA_INPUT).cast::<u32>(), 0);
            write_volatile(self.dma.ptr(DMA_INPUT + 4).cast::<u32>(), 3);
            let slot_context = self.dma.ptr(DMA_INPUT + 32);
            write_volatile(slot_context.cast::<u32>(), (u32::from(speed) << 20) | (1 << 27));
            write_volatile(slot_context.add(4).cast::<u32>(), u32::from(port) << 16);
            let ep0 = self.dma.ptr(DMA_INPUT + 64);
            // Endpoint context: DW0 state/mult/interval, DW1 CErr/type/burst/
            // max-packet, DW2-DW3 TR dequeue pointer, DW4 average TRB length.
            write_volatile(ep0.cast::<u32>(), 0);
            write_volatile(ep0.add(4).cast::<u32>(), (3 << 1) | (4 << 3) | (64 << 16));
            write_volatile(ep0.add(8).cast::<u32>(), (transfer | 1) as u32);
            write_volatile(ep0.add(12).cast::<u32>(), (transfer >> 32) as u32);
            write_volatile(ep0.add(16).cast::<u32>(), 8);
            let dcbaa = self.dma.ptr(DMA_DCBAAP + usize::from(slot) * 8);
            write_volatile(dcbaa.cast::<u32>(), device as u32);
            write_volatile(dcbaa.add(4).cast::<u32>(), (device >> 32) as u32);
        }
        let event = self.command([input as u32, (input >> 32) as u32, 0, (TRB_TYPE_ADDRESS_DEVICE << 10) | (u32::from(slot) << 24)]);
        let Some(event) = event else {
            crate::log::warn!("xhci", "Address Device slot={slot} did not complete");
            return false;
        };
        let code = event[2] >> 24;
        if code != 1 {
            crate::log::warn!(
                "xhci",
                "Address Device slot={slot} failed: completion={code} event={event:08x?} input={input:#x} transfer={transfer:#x} device={device:#x}"
            );
            return false;
        }
        true
    }

    fn reset_port(&self, port: u8) -> bool {
        let initial = self.portsc(port);
        if initial & PORTSC_PP == 0 {
            self.write_portsc(port, initial | PORTSC_PP);
            let mut deadline = crate::time::Deadline::after_ms(100);
            while !deadline.expired() && self.portsc(port) & PORTSC_PP == 0 {
                core::hint::spin_loop();
            }
        }
        let current = self.portsc(port);
        if current & PORTSC_CCS == 0 {
            return false;
        }
        // Clear stale connect/reset-change bits and request a port reset.
        self.write_portsc(port, current | PORTSC_PR | PORTSC_CSC | PORTSC_PRC);
        let mut deadline = crate::time::Deadline::after_ms(2_000);
        loop {
            let status = self.portsc(port);
            if status & PORTSC_PRC != 0 {
                // Clear the reset/connect change bits, then wait for the port
                // to become enabled before issuing Address Device.
                self.write_portsc(port, status | PORTSC_PRC | PORTSC_CSC);
                let mut enabled = crate::time::Deadline::after_ms(2_000);
                loop {
                    let after = self.portsc(port);
                    if after & PORTSC_PED != 0 && (after & PORTSC_PLS) >> 5 == 0 {
                        return after & PORTSC_CCS != 0;
                    }
                    if enabled.expired() {
                        return false;
                    }
                    core::hint::spin_loop();
                }
            }
            if deadline.expired() {
                return false;
            }
            core::hint::spin_loop();
        }
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.write32(self.operational, 0);
        let _ = self.wait_halted(true, 1_000);
    }
}

fn probe(device: &pci::Device) -> Option<Controller> {
    let address = device.address;
    let Some(Bar::Memory { base, .. }) = pci::bar(address, 0) else {
        crate::log::warn!("xhci", "{} has no memory BAR0", address.location());
        return None;
    };
    if base == 0 {
        return None;
    }
    let device_claim = pci::claim_device(address, "xhci").ok()?;
    let bar_claim = pci::claim_bar(address, 0, "xhci").ok()?;
    let mapped = crate::memory::paging::map_mmio(base, BAR_BYTES).ok()?.as_u64();
    // Enable memory decoding and bus mastering. Configuration writes are safe
    // because the function and BAR are exclusively claimed above.
    let command = cfg_read32(address.bus, address.device, address.function, 0x04);
    cfg_write32(address.bus, address.device, address.function, 0x04, ((command & 0xffff) | 0x6) & !(1 << 10));
    let dma = DmaBuffer::allocate_legacy(DMA_PAGES, 1)?;
    // SAFETY: the arena is owned and zeroed before any controller access.
    unsafe { core::ptr::write_bytes(dma.ptr(0), 0, DMA_PAGES * 4096) };
    // SAFETY: BAR0 was mapped for the capability register window; these are
    // architectural byte/dword reads from that mapping.
    let caplength = (unsafe { read_volatile(mapped as *const u8) }) as u64;
    // SAFETY: as above, inside the mapped xHCI capability window.
    let hcsparams1 = unsafe { read_volatile((mapped + 0x04) as *const u32) };
    // SAFETY: as above; HCCPARAMS1 is the documented capability dword.
    let hccparams1 = unsafe { read_volatile((mapped + 0x10) as *const u32) };
    // SAFETY: as above; DBOFF points at the doorbell array within BAR0.
    let dboff = unsafe { read_volatile((mapped + 0x14) as *const u32) } as u64;
    // SAFETY: as above; RTSOFF points at the runtime register window within BAR0.
    let rtsoff = unsafe { read_volatile((mapped + 0x18) as *const u32) } as u64;
    let max_slots = (hcsparams1 & 0xff) as u8;
    let max_ports = ((hcsparams1 >> 24) & 0xff) as u8;
    let operational = caplength;
    let runtime = rtsoff;
    // ERST entry: event ring base and 64 entries.
    let event_ring = dma.physical().as_u64() + DMA_EVENT_RING as u64;
    // SAFETY: ERST is inside the owned DMA arena.
    unsafe {
        write_volatile(dma.ptr(DMA_ERST).cast::<u32>(), event_ring as u32);
        write_volatile(dma.ptr(DMA_ERST + 4).cast::<u32>(), (event_ring >> 32) as u32);
        write_volatile(dma.ptr(DMA_ERST + 8).cast::<u32>(), 64);
    }
    let mut controller = Controller {
        base: mapped,
        operational,
        runtime,
        doorbell: dboff,
        max_slots,
        max_ports,
        dma,
        command_cycle: true,
        command_index: 0,
        event_cycle: true,
        event_index: 0,
        _device_claim: device_claim,
        _bar_claim: bar_claim,
    };
    if controller.reset().is_err() {
        crate::log::error!("xhci", "controller {} reset/start failed", address.location());
        return None;
    }
    crate::log::info!(
        "xhci",
        "controller {} BAR0={base:#x} ports={} slots={} caplength={caplength} hccparams1={hccparams1:#x}; running",
        address.location(),
        max_ports,
        max_slots
    );
    Some(controller)
}

/// Initializes the first xHCI controller found by PCI enumeration. Connected
/// ports are reset and one slot is enabled/addressed; HID transfer rings are
/// not started yet.
pub fn init() {
    if CONTROLLER.lock().is_some() {
        return;
    }
    let Some(devices) = pci::devices() else { return };
    for device in devices {
        if device.class != 0x0c || device.subclass != 0x03 || device.prog_if != 0x30 {
            continue;
        }
        if let Some(mut controller) = probe(device) {
            let mut first = None;
            for port in 1..=controller.max_ports {
                let status = controller.portsc(port);
                if status & PORTSC_CCS == 0 {
                    continue;
                }
                let speed = ((status & PORTSC_SPEED) >> 10) as u8;
                let connected = controller.reset_port(port);
                crate::log::info!("xhci", "port {port}: connected speed={speed} pls={} reset_ok={connected}", (status & PORTSC_PLS) >> 5);
                if connected && first.is_none() {
                    first = Some((port, speed));
                }
            }
            if let Some((port, speed)) = first
                && let Some(slot) = controller.enable_slot()
            {
                crate::log::info!("xhci", "device slot {slot} enabled for port {port}");
                if controller.address_device(slot, speed, port) {
                    crate::log::info!("xhci", "device slot {slot} addressed on port {port}; HID transfers NOT STARTED");
                }
            }
            crate::sysinfo::record_selftest(
                "xhci",
                &format!("ports={} slots={} controller=ready", controller.max_ports, controller.max_slots),
            );
            *CONTROLLER.lock() = Some(controller);
            return;
        }
    }
}

/// `/sys/usb` inventory and explicit limitations.
pub fn report_text() -> String {
    let guard = CONTROLLER.lock();
    let Some(controller) = guard.as_ref() else {
        return String::from("xhci: not present or not initialized\nusb_hid=not_implemented\n");
    };
    let mut out = format!(
        "xhci: ready\nports={}\nslots={}\nusb_hid=not_implemented\nusb_keyboard=not_implemented\nusb_mouse=not_implemented\n",
        controller.max_ports, controller.max_slots
    );
    for port in 1..=controller.max_ports {
        let status = controller.portsc(port);
        out.push_str(&format!(
            "port {port}: connected={} enabled={} speed={} pls={}\n",
            status & PORTSC_CCS != 0,
            status & PORTSC_PED != 0,
            (status & PORTSC_SPEED) >> 10,
            (status & PORTSC_PLS) >> 5
        ));
    }
    out
}
