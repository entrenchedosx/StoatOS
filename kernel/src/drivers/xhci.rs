//! Bounded xHCI controller and USB HID support.
//!
//! The controller is reset, command/event rings are created, direct-attached
//! ports are reset, and each device is addressed through xHCI. USB standard
//! control transfers read real descriptors and select the configuration. HID
//! boot keyboards and mice then use interrupt-IN transfer rings.
//!
//! Completion is polled from the desktop loop; no xHCI interrupt/MSI path is
//! claimed. Every buffer and ring lives in one owned, contiguous, page-aligned
//! DMA arena below 4 GiB. Malformed descriptor lengths, unsupported HID
//! interfaces and transfer errors are rejected without fabricating input.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};

use stoat_input::key::Key;
use stoat_input::keymap;
use stoat_input::mouse::{Buttons, Pointer, PointerKind, RawMouse};
use stoat_input::{InputEvent, KeyEvent, Modifiers};

use crate::drivers::dma::DmaBuffer;
use crate::input;
use crate::drivers::bounds;
use crate::pci::{self, Bar, Claim as PciClaim};
use crate::sync::SpinLock;

const BAR_BYTES: u64 = 0x4000;
const DMA_CMD_RING: usize = 0x0000;
const DMA_EVENT_RING: usize = 0x1000;
const DMA_ERST: usize = 0x2000;
const DMA_DCBAAP: usize = 0x3000;
const DMA_INPUT: usize = 0x4000;
const DEVICE_CONTEXT_BASE: usize = 0x5000;
// Four one-page EP0 rings (slots 1..4), then four one-page interrupt rings,
// then four control buffers and four report buffers. These ranges must never
// overlap: an overlapping EP0 ring corrupts another device's HID TRBs.
const EP0_RING_BASE: usize = 0x9000;
const INT_RING_BASE: usize = 0xd000;
const CONTROL_BUFFER_BASE: usize = 0x11000;
const REPORT_BUFFER_BASE: usize = 0x15000;
const MAX_HID_DEVICES: usize = 4;
const DMA_PAGES: usize = 32;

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

const TRB_NORMAL: u32 = 1;
const TRB_SETUP: u32 = 2;
const TRB_DATA: u32 = 3;
const TRB_STATUS: u32 = 4;
const TRB_ENABLE_SLOT: u32 = 9;
const TRB_DISABLE_SLOT: u32 = 10;
const TRB_ADDRESS_DEVICE: u32 = 11;
const TRB_CONFIGURE_ENDPOINT: u32 = 12;
const TRB_EVALUATE_CONTEXT: u32 = 13;
const TRB_TRANSFER: u32 = 32;
const TRB_COMMAND_COMPLETION: u32 = 33;

const COMPLETION_SUCCESS: u32 = 1;
const COMPLETION_SHORT_PACKET: u32 = 13;

const HID_KEYBOARD_REPORT: usize = 8;
const HID_MOUSE_REPORT_MIN: usize = 3;
const HID_MOUSE_REPORT_WHEEL: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HidKind {
    Keyboard,
    Mouse,
}

#[derive(Clone, Copy)]
struct ParsedConfig {
    kind: HidKind,
    interface: u8,
    interface_class: u8,
    interface_subclass: u8,
    interface_protocol: u8,
    config_value: u8,
    endpoint: u8,
    max_packet: u16,
    interval: u8,
    report_length: u16,
}

struct UsbKeyboard {
    down: [bool; Key::COUNT],
    held: [u8; 6],
    caps_lock: bool,
    num_lock: bool,
}

impl UsbKeyboard {
    const fn new() -> Self {
        Self { down: [false; Key::COUNT], held: [0; 6], caps_lock: false, num_lock: false }
    }

    fn modifiers(&self) -> Modifiers {
        let mut modifiers = Modifiers::empty();
        if self.down[Key::LeftShift as usize] || self.down[Key::RightShift as usize] {
            modifiers.insert(Modifiers::SHIFT);
        }
        if self.down[Key::LeftCtrl as usize] || self.down[Key::RightCtrl as usize] {
            modifiers.insert(Modifiers::CTRL);
        }
        if self.down[Key::LeftAlt as usize] || self.down[Key::RightAlt as usize] {
            modifiers.insert(Modifiers::ALT);
        }
        if self.down[Key::LeftMeta as usize] || self.down[Key::RightMeta as usize] {
            modifiers.insert(Modifiers::META);
        }
        if self.caps_lock {
            modifiers.insert(Modifiers::CAPS_LOCK);
        }
        if self.num_lock {
            modifiers.insert(Modifiers::NUM_LOCK);
        }
        modifiers
    }

    fn emit(&self, key: Key, pressed: bool) {
        let modifiers = self.modifiers();
        let character = if pressed { keymap::translate(key, modifiers) } else { None };
        input::push(InputEvent::Key(KeyEvent { key, pressed, repeat: false, modifiers, character }));
    }

    fn release_all(&mut self) {
        for usage in self.held {
            if usage != 0
                && let Some(key) = usage_key(usage)
                && self.down[key as usize]
            {
                self.down[key as usize] = false;
                self.emit(key, false);
            }
        }
        self.held = [0; 6];
        self.down = [false; Key::COUNT];
    }

    /// Decodes one boot-keyboard report. Duplicate reports produce no new
    /// key-down event; the set difference is the only source of press/release.
    fn decode(&mut self, report: &[u8]) {
        if report.len() < HID_KEYBOARD_REPORT {
            crate::log::warn!("xdci", "short keyboard report {}", report.len());
            return;
        }
        if report[2..8].iter().any(|&usage| (1..=3).contains(&usage)) {
            // ErrorRollOver, POSTFail or ErrorUndefined: release everything
            // rather than pretending an arbitrary key was pressed.
            self.release_all();
            crate::log::warn!("xhci", "keyboard rollover/error report; released all keys");
            return;
        }

        let modifier_bits = [
            (0x01, Key::LeftCtrl),
            (0x02, Key::LeftShift),
            (0x04, Key::LeftAlt),
            (0x08, Key::LeftMeta),
            (0x10, Key::RightCtrl),
            (0x20, Key::RightShift),
            (0x40, Key::RightAlt),
            (0x80, Key::RightMeta),
        ];
        let mut changed = [None; 8];
        for (index, &(bit, key)) in modifier_bits.iter().enumerate() {
            let pressed = report[0] & bit != 0;
            if pressed != self.down[key as usize] {
                self.down[key as usize] = pressed;
                changed[index] = Some((key, pressed));
            }
        }
        for (key, pressed) in changed.into_iter().flatten() {
            self.emit(key, pressed);
        }

        let mut new_keys = [0u8; 6];
        for (slot, &usage) in report[2..8].iter().enumerate() {
            new_keys[slot] = usage;
        }
        for usage in self.held {
            if usage != 0
                && !new_keys.contains(&usage)
                && let Some(key) = usage_key(usage)
                && self.down[key as usize]
            {
                self.down[key as usize] = false;
                self.emit(key, false);
            }
        }
        for usage in new_keys {
            if usage == 0 || self.held.contains(&usage) {
                continue;
            }
            let Some(key) = usage_key(usage) else { continue };
            if self.down[key as usize] {
                continue;
            }
            if key == Key::CapsLock {
                self.caps_lock = !self.caps_lock;
            }
            if key == Key::NumLock {
                self.num_lock = !self.num_lock;
            }
            self.down[key as usize] = true;
            self.emit(key, true);
        }
        self.held = new_keys;
    }
}

struct HidDevice {
    slot: u8,
    port: u8,
    speed: u8,
    kind: HidKind,
    interface: u8,
    vendor: u16,
    product: u16,
    endpoint: u8,
    ep_dci: u8,
    max_packet: u16,
    interval: u8,
    report_len: usize,
    ep0_ring: usize,
    int_ring: usize,
    control_buffer: usize,
    report_buffer: usize,
    ep0_index: usize,
    ep0_cycle: bool,
    int_index: usize,
    int_cycle: bool,
    pending: bool,
    configured: bool,
    alive: bool,
    reports: u32,
    keyboard: UsbKeyboard,
    pointer: Option<Pointer>,
}

impl HidDevice {
    fn new(slot: u8, port: u8, speed: u8) -> Option<Self> {
        let index = usize::from(slot).checked_sub(1)?;
        if index >= MAX_HID_DEVICES {
            return None;
        }
        Some(Self {
            slot,
            port,
            speed,
            kind: HidKind::Keyboard,
            interface: 0,
            vendor: 0,
            product: 0,
            endpoint: 0,
            ep_dci: 0,
            max_packet: 0,
            interval: 0,
            report_len: 0,
            ep0_ring: EP0_RING_BASE + index * 0x1000,
            int_ring: INT_RING_BASE + index * 0x1000,
            control_buffer: CONTROL_BUFFER_BASE + index * 0x1000,
            report_buffer: REPORT_BUFFER_BASE + index * 0x1000,
            ep0_index: 0,
            ep0_cycle: true,
            int_index: 0,
            int_cycle: true,
            pending: false,
            configured: false,
            alive: true,
            reports: 0,
            keyboard: UsbKeyboard::new(),
            pointer: None,
        })
    }

    fn decode(&mut self, report: &[u8]) {
        if !self.alive || !self.configured {
            return;
        }
        match self.kind {
            HidKind::Keyboard => {
                if report.len() >= HID_KEYBOARD_REPORT {
                    crate::log::info!("xhci", "keyboard report modifiers={:#04x} usages={:02x?}", report[0], &report[2..8]);
                }
                self.keyboard.decode(report)
            }
            HidKind::Mouse => {
                if report.len() < HID_MOUSE_REPORT_MIN {
                    crate::log::warn!("xhci", "short mouse report {}", report.len());
                    return;
                }
                let mut buttons = Buttons::none();
                buttons.set(stoat_input::Button::Left, report[0] & 1 != 0);
                buttons.set(stoat_input::Button::Right, report[0] & 2 != 0);
                buttons.set(stoat_input::Button::Middle, report[0] & 4 != 0);
                let wheel = if report.len() >= HID_MOUSE_REPORT_WHEEL { report[3] as i8 } else { 0 };
                let raw = RawMouse { dx: i16::from(report[1] as i8), dy: i16::from(report[2] as i8), wheel, buttons };
                if self.pointer.is_none() {
                    self.pointer = Some(Pointer::new(1280, 800));
                }
                let mut reports = self.reports;
                if let Some(pointer) = self.pointer.as_mut() {
                    for event in pointer.apply(raw).iter() {
                        let first_reports = reports < 4;
                        reports = reports.saturating_add(1);
                        if first_reports || event.kind != PointerKind::Move {
                            crate::log::info!(
                                "xhci",
                                "mouse event {:?} x={} y={} buttons={}",
                                event.kind,
                                event.x,
                                event.y,
                                if event.buttons.any() { "down" } else { "none" }
                            );
                        }
                        input::push(InputEvent::Pointer(*event));
                    }
                }
                self.reports = reports;
            }
        }
    }

    fn release_inputs(&mut self) {
        self.keyboard.release_all();
        if let Some(pointer) = self.pointer.as_mut() {
            for event in pointer.apply(RawMouse { dx: 0, dy: 0, wheel: 0, buttons: Buttons::none() }).iter() {
                input::push(InputEvent::Pointer(*event));
            }
        }
    }
}

struct Controller {
    address: pci::Address,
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
    devices: Vec<HidDevice>,
    screen: Option<(i32, i32)>,
    last_scan: u64,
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

fn write_ring_trb(base: usize, ring: usize, index: &mut usize, cycle: &mut bool, mut dwords: [u32; 4]) {
    let at = (base + ring + *index * 16) as *mut u8;
    dwords[3] = (dwords[3] & !1) | u32::from(*cycle);
    // SAFETY: the ring slot is inside this driver's owned DMA arena and the
    // caller keeps the ring index bounded to its 256 entries.
    unsafe {
        for (offset, value) in dwords.iter().enumerate() {
            write_volatile(at.add(offset * 4).cast::<u32>(), *value);
        }
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    *index += 1;
    if *index == 256 {
        *index = 0;
        *cycle = !*cycle;
    }
}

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
        self.write32(self.runtime + 0x20, 1);
        self.write32(self.operational, USBCMD_RS);
        if !self.wait_halted(false, 2_000) {
            return Err(());
        }
        Ok(())
    }

    fn event_now(&mut self) -> Option<[u32; 4]> {
        let at = self.dma.ptr(DMA_EVENT_RING + self.event_index * 16);
        // SAFETY: the event ring segment is owned by this driver and the index
        // is bounded to its 64 entries.
        let event = unsafe {
            [
                read_volatile(at.cast::<u32>()),
                read_volatile(at.add(4).cast::<u32>()),
                read_volatile(at.add(8).cast::<u32>()),
                read_volatile(at.add(12).cast::<u32>()),
            ]
        };
        if (event[3] & 1 != 0) != self.event_cycle {
            return None;
        }
        self.event_index += 1;
        if self.event_index == 64 {
            self.event_index = 0;
            self.event_cycle = !self.event_cycle;
        }
        let event_ring = self.dma.physical().as_u64() + DMA_EVENT_RING as u64;
        self.write64(self.runtime + 0x38, event_ring + (self.event_index * 16) as u64);
        Some(event)
    }

    fn event(&mut self, timeout_ms: u64) -> Option<[u32; 4]> {
        let mut deadline = crate::time::Deadline::after_ms(timeout_ms);
        loop {
            if let Some(event) = self.event_now() {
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
            if kind == TRB_COMMAND_COMPLETION {
                return Some(event);
            }
            if kind == TRB_TRANSFER {
                self.handle_transfer(event);
            }
            if deadline.expired() {
                return None;
            }
        }
    }

    fn write_trb(&self, ring: usize, index: &mut usize, cycle: &mut bool, dwords: [u32; 4]) {
        let base = self.dma.virtual_address() as usize;
        write_ring_trb(base, ring, index, cycle, dwords);
    }

    fn enable_slot(&mut self) -> Option<u8> {
        let event = self.command([0, 0, 0, TRB_ENABLE_SLOT << 10])?;
        let code = event[2] >> 24;
        let slot = (event[3] >> 24) as u8;
        if code != COMPLETION_SUCCESS || slot == 0 || slot > self.max_slots {
            crate::log::warn!(
                "xhci",
                "Enable Slot failed: completion={code} slot={slot} max_slots={}",
                self.max_slots
            );
            return None;
        }
        Some(slot)
    }

    fn disable_slot(&mut self, slot: u8) {
        let _ = self.command([0, 0, 0, (TRB_DISABLE_SLOT << 10) | (u32::from(slot) << 24)]);
        let at = self.dma.ptr(DMA_DCBAAP + usize::from(slot) * 8);
        // SAFETY: the DCBAA entry is inside the owned arena.
        unsafe {
            write_volatile(at.cast::<u32>(), 0);
            write_volatile(at.add(4).cast::<u32>(), 0);
        }
    }

    fn address_device(&mut self, slot: u8, speed: u8, port: u8, max_packet: u8) -> bool {
        if slot > self.max_slots {
            return false;
        }
        let Some(index) = usize::from(slot).checked_sub(1).filter(|&i| i < MAX_HID_DEVICES) else {
            return false;
        };
        let input = self.dma.physical().as_u64() + DMA_INPUT as u64;
        let transfer = self.dma.physical().as_u64() + (EP0_RING_BASE + index * 0x1000) as u64;
        let device = self.dma.physical().as_u64() + (DEVICE_CONTEXT_BASE + index * 0x1000) as u64;
        // SAFETY: input/device/EP0 areas are owned by this driver. Input control
        // context: A0 (slot) and A1 (EP0), then slot and EP0 contexts.
        unsafe {
            core::ptr::write_bytes(self.dma.ptr(DMA_INPUT), 0, 4096);
            core::ptr::write_bytes(self.dma.ptr(DEVICE_CONTEXT_BASE + index * 0x1000), 0, 4096);
            core::ptr::write_bytes(self.dma.ptr(EP0_RING_BASE + index * 0x1000), 0, 4096);
            write_volatile(self.dma.ptr(DMA_INPUT).cast::<u32>(), 0);
            write_volatile(self.dma.ptr(DMA_INPUT + 4).cast::<u32>(), 3);
            let slot_context = self.dma.ptr(DMA_INPUT + 32);
            write_volatile(slot_context.cast::<u32>(), (u32::from(speed) << 20) | (1 << 27));
            write_volatile(slot_context.add(4).cast::<u32>(), u32::from(port) << 16);
            let ep0 = self.dma.ptr(DMA_INPUT + 64);
            write_volatile(ep0.cast::<u32>(), 0);
            write_volatile(ep0.add(4).cast::<u32>(), (3 << 1) | (4 << 3) | (u32::from(max_packet) << 16));
            write_volatile(ep0.add(8).cast::<u32>(), (transfer | 1) as u32);
            write_volatile(ep0.add(12).cast::<u32>(), (transfer >> 32) as u32);
            write_volatile(ep0.add(16).cast::<u32>(), 8);
            let dcbaa = self.dma.ptr(DMA_DCBAAP + usize::from(slot) * 8);
            write_volatile(dcbaa.cast::<u32>(), device as u32);
            write_volatile(dcbaa.add(4).cast::<u32>(), (device >> 32) as u32);
        }
        let event = self.command([input as u32, (input >> 32) as u32, 0, (TRB_ADDRESS_DEVICE << 10) | (u32::from(slot) << 24)]);
        let Some(event) = event else {
            crate::log::warn!("xhci", "Address Device slot={slot} did not complete");
            return false;
        };
        let code = event[2] >> 24;
        if code != COMPLETION_SUCCESS {
            crate::log::warn!("xhci", "Address Device slot={slot} failed: completion={code}");
            return false;
        }
        true
    }

    fn evaluate_ep0(&mut self, device: &mut HidDevice, max_packet: u8) -> bool {
        let input = self.dma.physical().as_u64() + DMA_INPUT as u64;
        let ring = self.dma.physical().as_u64() + device.ep0_ring as u64;
        let dequeue = ring + (device.ep0_index * 16) as u64;
        let dequeue = (dequeue & !1) | u64::from(device.ep0_cycle);
        // SAFETY: the input context is owned by this driver. The slot context
        // describes the already-addressed direct-attached device; the EP0
        // context updates the packet size and current dequeue position.
        unsafe {
            core::ptr::write_bytes(self.dma.ptr(DMA_INPUT), 0, 4096);
            write_volatile(self.dma.ptr(DMA_INPUT).cast::<u32>(), 0);
            write_volatile(self.dma.ptr(DMA_INPUT + 4).cast::<u32>(), 3);
            let slot_context = self.dma.ptr(DMA_INPUT + 32);
            write_volatile(slot_context.cast::<u32>(), (u32::from(device.speed) << 20) | (1 << 27));
            write_volatile(slot_context.add(4).cast::<u32>(), u32::from(device.port) << 16);
            let ep0 = self.dma.ptr(DMA_INPUT + 64);
            write_volatile(ep0.cast::<u32>(), 0);
            write_volatile(ep0.add(4).cast::<u32>(), (3 << 1) | (4 << 3) | (u32::from(max_packet) << 16));
            write_volatile(ep0.add(8).cast::<u32>(), dequeue as u32);
            write_volatile(ep0.add(12).cast::<u32>(), (dequeue >> 32) as u32);
            write_volatile(ep0.add(16).cast::<u32>(), 8);
        }
        let event = self.command([input as u32, (input >> 32) as u32, 0, (TRB_EVALUATE_CONTEXT << 10) | (u32::from(device.slot) << 24)]);
        let Some(event) = event else {
            crate::log::warn!("xhci", "Evaluate Context slot={} did not complete", device.slot);
            return false;
        };
        let code = event[2] >> 24;
        if code != COMPLETION_SUCCESS {
            crate::log::warn!("xhci", "Evaluate Context slot={} failed: completion={code}", device.slot);
            return false;
        }
        device.max_packet = u16::from(max_packet);
        true
    }

    /// `request` packs bmRequestType in the low byte and bRequest in the high
    /// byte. Keeping them together stays within the kernel's clippy argument
    /// limit without weakening the transfer checks.
    fn control(
        &mut self,
        device: &mut HidDevice,
        request: u16,
        value: u16,
        index: u16,
        data: &mut [u8],
        direction_in: bool,
    ) -> Result<usize, ()> {
        if data.len() > 4096 {
            return Err(());
        }
        let request_type = (request & 0xff) as u8;
        let request_code = (request >> 8) as u8;
        let buffer = self.dma.physical().as_u64() + device.control_buffer as u64;
        if !direction_in && !data.is_empty() {
            // SAFETY: the control buffer is owned by this device.
            unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), self.dma.ptr(device.control_buffer), data.len()) };
        }
        let length = data.len() as u16;
        let transfer_type: u32 = if data.is_empty() {
            0
        } else if direction_in {
            3
        } else {
            2
        };
        let setup = [
            u32::from(request_type) | (u32::from(request_code) << 8) | (u32::from(value) << 16),
            u32::from(index) | (u32::from(length) << 16),
            8,
            (TRB_SETUP << 10) | (1 << 6) | (transfer_type << 16),
        ];
        self.write_trb(device.ep0_ring, &mut device.ep0_index, &mut device.ep0_cycle, setup);
        if !data.is_empty() {
            self.write_trb(
                device.ep0_ring,
                &mut device.ep0_index,
                &mut device.ep0_cycle,
                [buffer as u32, (buffer >> 32) as u32, u32::from(length), (TRB_DATA << 10) | (u32::from(direction_in) << 16)],
            );
        }
        let status_direction = data.is_empty() || !direction_in;
        self.write_trb(
            device.ep0_ring,
            &mut device.ep0_index,
            &mut device.ep0_cycle,
            [0, 0, 0, (TRB_STATUS << 10) | (u32::from(status_direction) << 16) | (1 << 5)],
        );
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        self.write32(self.doorbell + u64::from(device.slot) * 4, 1);
        let mut deadline = crate::time::Deadline::after_ms(2_000);
        loop {
            let Some(event) = self.event(500) else { return Err(()) };
            let kind = (event[3] >> 10) & 0x3f;
            if kind == TRB_TRANSFER {
                let event_slot = (event[3] >> 24) as u8;
                let endpoint = ((event[3] >> 16) & 0x1f) as u8;
                if event_slot != device.slot || endpoint != 1 {
                    self.handle_transfer(event);
                    continue;
                }
                if event_slot == device.slot && endpoint == 1 {
                    let code = event[2] >> 24;
                    if code != COMPLETION_SUCCESS && code != COMPLETION_SHORT_PACKET {
                        crate::log::warn!("xhci", "control transfer failed slot={} request={request:#06x} completion={code}", device.slot);
                        return Err(());
                    }
                    let finish = usize::try_from(event[2] & 0x00ff_ffff).unwrap_or(usize::MAX);
                    let actual = data.len().saturating_sub(finish.min(data.len()));
                    if direction_in && !data.is_empty() {
                        // SAFETY: the controller completed the IN data stage into
                        // the owned control buffer. Only bytes the device
                        // actually returned are copied; the remainder is zeroed
                        // so a truncated descriptor cannot expose stale DMA.
                        unsafe {
                            core::ptr::copy_nonoverlapping(self.dma.ptr(device.control_buffer), data.as_mut_ptr(), actual);
                            core::ptr::write_bytes(data.as_mut_ptr().add(actual), 0, data.len() - actual);
                        }
                    }
                    return Ok(actual);
                }
            }
            if deadline.expired() {
                crate::log::warn!("xhci", "control transfer timed out slot={} request={request:#06x}", device.slot);
                return Err(());
            }
        }
    }

    fn get_descriptor(&mut self, device: &mut HidDevice, descriptor_type: u8, index: u8, language: u16, out: &mut [u8]) -> Result<(), ()> {
        self.control(device, 0x0680, (u16::from(descriptor_type) << 8) | u16::from(index), language, out, true).map(|_| ())
    }

    fn configure_endpoint(&mut self, device: &mut HidDevice) -> bool {
        let input = self.dma.physical().as_u64() + DMA_INPUT as u64;
        let ring = self.dma.physical().as_u64() + device.int_ring as u64;
        let dci = device.ep_dci;
        let interval = device.interval.clamp(1, 16);
        // SAFETY: the input context, endpoint context and interrupt ring are
        // owned by this driver; all offsets are fixed and bounded.
        unsafe {
            core::ptr::write_bytes(self.dma.ptr(DMA_INPUT), 0, 4096);
            write_volatile(self.dma.ptr(DMA_INPUT).cast::<u32>(), 0);
            write_volatile(self.dma.ptr(DMA_INPUT + 4).cast::<u32>(), 1 | (1 << u32::from(dci)));
            let slot_context = self.dma.ptr(DMA_INPUT + 32);
            write_volatile(slot_context.cast::<u32>(), (u32::from(device.speed) << 20) | (3 << 27));
            write_volatile(slot_context.add(4).cast::<u32>(), u32::from(device.port) << 16);
            let ep = self.dma.ptr(DMA_INPUT + 32 + usize::from(dci) * 32);
            write_volatile(ep.cast::<u32>(), 1 | (u32::from(interval) << 16));
            write_volatile(ep.add(4).cast::<u32>(), (3 << 1) | (7 << 3) | (u32::from(device.max_packet) << 16));
            write_volatile(ep.add(8).cast::<u32>(), (ring | 1) as u32);
            write_volatile(ep.add(12).cast::<u32>(), (ring >> 32) as u32);
            write_volatile(ep.add(16).cast::<u32>(), 8);
        }
        let event = self.command([input as u32, (input >> 32) as u32, 0, (TRB_CONFIGURE_ENDPOINT << 10) | (u32::from(device.slot) << 24)]);
        let Some(event) = event else {
            crate::log::warn!("xhci", "Configure Endpoint slot={} did not complete", device.slot);
            return false;
        };
        let code = event[2] >> 24;
        if code != COMPLETION_SUCCESS {
            crate::log::warn!("xhci", "Configure Endpoint slot={} failed: completion={code}", device.slot);
            return false;
        }
        device.configured = true;
        true
    }

    fn arm_interrupt(&mut self, index: usize) {
        if index >= self.devices.len() {
            return;
        }
        let (slot, dci, ring, buffer, length) = {
            let device = &self.devices[index];
            if !device.alive || !device.configured || device.pending || device.report_len == 0 {
                return;
            }
            let buffer = self.dma.physical().as_u64() + device.report_buffer as u64;
            (device.slot, device.ep_dci, device.int_ring, buffer, device.report_len)
        };
        let base = self.dma.virtual_address() as usize;
        // Clear the owned report buffer so a controller completion that omits
        // its transfer length cannot make stale bytes look like a new report.
        // The HID boot report length is fixed and validated at enumeration.
        // SAFETY: the report buffer belongs to this device.
        unsafe { core::ptr::write_bytes(self.dma.ptr(self.devices[index].report_buffer), 0, length) };
        let mut ring_index = self.devices[index].int_index;
        let mut ring_cycle = self.devices[index].int_cycle;
        write_ring_trb(
            base,
            ring,
            &mut ring_index,
            &mut ring_cycle,
            // IOC only. Bit 16 is ISP, not a direction bit for a Normal TRB;
            // setting it would request a completion for short (including
            // zero-length NAK) packets.
            [buffer as u32, (buffer >> 32) as u32, length as u32, (TRB_NORMAL << 10) | (1 << 5)],
        );
        self.devices[index].int_index = ring_index;
        self.devices[index].int_cycle = ring_cycle;
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        self.write32(self.doorbell + u64::from(slot) * 4, u32::from(dci));
        self.devices[index].pending = true;
    }

    fn enumerate(&mut self, device: &mut HidDevice) -> Result<(), ()> {
        let mut first = [0u8; 8];
        self.get_descriptor(device, 1, 0, 0, &mut first)?;
        if first[0] < 8 || first[1] != 1 {
            return Err(());
        }
        let max_packet = first[7];
        if !matches!(max_packet, 8 | 16 | 32 | 64) {
            crate::log::warn!("xhci", "invalid EP0 max packet {max_packet}");
            return Err(());
        }
        if !self.evaluate_ep0(device, max_packet) {
            return Err(());
        }

        let mut descriptor = [0u8; 18];
        self.get_descriptor(device, 1, 0, 0, &mut descriptor)?;
        if descriptor[0] < 18 || descriptor[1] != 1 {
            return Err(());
        }
        device.vendor = u16::from_le_bytes([descriptor[8], descriptor[9]]);
        device.product = u16::from_le_bytes([descriptor[10], descriptor[11]]);
        crate::log::info!(
            "xhci",
            "device slot={} vendor={:04x} product={:04x} class={} subclass={} protocol={} ep0_max_packet={}",
            device.slot,
            device.vendor,
            device.product,
            descriptor[4],
            descriptor[5],
            descriptor[6],
            max_packet
        );

        let mut header = [0u8; 9];
        self.get_descriptor(device, 2, 0, 0, &mut header)?;
        if header[0] < 9 || header[1] != 2 {
            return Err(());
        }
        let total = usize::from(u16::from_le_bytes([header[2], header[3]]));
        if !(9..=4096).contains(&total) {
            crate::log::warn!("xhci", "invalid configuration length {total}");
            return Err(());
        }
        let mut configuration = vec![0u8; total];
        self.get_descriptor(device, 2, 0, 0, &mut configuration)?;
        let parsed = parse_hid_config(&configuration).ok_or_else(|| {
            crate::log::warn!("xhci", "no supported HID boot interface in configuration");
        })?;
        crate::log::info!(
            "xhci",
            "configuration slot={} value={} interface={} class={} subclass={} protocol={} endpoints=1",
            device.slot,
            parsed.config_value,
            parsed.interface,
            parsed.interface_class,
            parsed.interface_subclass,
            parsed.interface_protocol
        );

        device.kind = parsed.kind;
        device.interface = parsed.interface;
        device.endpoint = parsed.endpoint;
        device.max_packet = parsed.max_packet;
        device.interval = parsed.interval;
        device.report_len = match parsed.kind {
            HidKind::Keyboard => HID_KEYBOARD_REPORT,
            HidKind::Mouse => {
                if parsed.max_packet as usize >= HID_MOUSE_REPORT_WHEEL {
                    HID_MOUSE_REPORT_WHEEL
                } else {
                    HID_MOUSE_REPORT_MIN
                }
            }
        };

        // Standard SET_CONFIGURATION, SET_INTERFACE and HID SET_PROTOCOL(0).
        self.control(device, 0x0900, u16::from(parsed.config_value), 0, &mut [], false)?;
        self.control(device, 0x0b01, 0, u16::from(device.interface), &mut [], false)?;
        self.control(device, 0x0b21, 0, u16::from(device.interface), &mut [], false)?;

        if parsed.report_length > 0 {
            let length = usize::from(parsed.report_length).min(512);
            let mut report = vec![0u8; length];
            // The HID report descriptor is an interface-recipient standard
            // request (bmRequestType 0x81), not a device request.
            match self.control(device, 0x0681, 0x2200, u16::from(device.interface), &mut report, true) {
                Ok(bytes_read) => crate::log::info!(
                    "xhci",
                    "HID report descriptor slot={} interface={} bytes={} first={:02x?}",
                    device.slot,
                    device.interface,
                    bytes_read,
                    &report[..bytes_read.min(16)]
                ),
                Err(()) => crate::log::warn!("xhci", "HID report descriptor read failed slot={}", device.slot),
            }
        }

        let endpoint_number = parsed.endpoint & 0x0f;
        if endpoint_number == 0 || endpoint_number > 15 {
            return Err(());
        }
        device.ep_dci = (endpoint_number << 1) | 1;
        if !self.configure_endpoint(device) {
            return Err(());
        }
        crate::log::info!(
            "xhci",
            "{} ready slot={} port={} vendor={:04x} product={:04x} interface={} class=3 endpoint={:#04x} dci={} max_packet={} interval={} report={}",
            match device.kind {
                HidKind::Keyboard => "keyboard",
                HidKind::Mouse => "mouse",
            },
            device.slot,
            device.port,
            device.vendor,
            device.product,
            device.interface,
            device.endpoint,
            device.ep_dci,
            device.max_packet,
            device.interval,
            device.report_len
        );
        Ok(())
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
        self.write_portsc(port, current | PORTSC_PR | PORTSC_CSC | PORTSC_PRC);
        let mut deadline = crate::time::Deadline::after_ms(2_000);
        loop {
            let status = self.portsc(port);
            if status & PORTSC_PRC != 0 {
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

    /// Re-scans connected ports. Existing devices are left alone; a newly
    /// attached device is reset, addressed and enumerated. This is also the
    /// reconnect path after a disconnect removed its old entry.
    fn scan_ports(&mut self) -> (usize, usize) {
        let mut keyboards = 0usize;
        let mut mice = 0usize;
        for port in 1..=self.max_ports {
            if self.portsc(port) & PORTSC_CCS == 0 || self.devices.iter().any(|device| device.port == port) {
                continue;
            }
            let status = self.portsc(port);
            let speed = ((status & PORTSC_SPEED) >> 10) as u8;
            let connected = self.reset_port(port);
            crate::log::info!("xhci", "port {port}: connected speed={speed} pls={} reset_ok={connected}", (status & PORTSC_PLS) >> 5);
            if !connected {
                continue;
            }
            let Some(slot) = self.enable_slot() else { continue };
            let initial_packet = if speed == 3 { 64 } else { 8 };
            if !self.address_device(slot, speed, port, initial_packet) {
                self.disable_slot(slot);
                continue;
            }
            let Some(mut hid) = HidDevice::new(slot, port, speed) else {
                self.disable_slot(slot);
                continue;
            };
            match self.enumerate(&mut hid) {
                Ok(()) => {
                    if hid.kind == HidKind::Mouse {
                        if let Some((width, height)) = self.screen {
                            hid.pointer = Some(Pointer::new(width, height));
                        }
                        mice += 1;
                    } else {
                        keyboards += 1;
                    }
                    self.devices.push(hid);
                    crate::log::info!("xhci", "USB HID device attached slot={slot} port={port}");
                }
                Err(()) => {
                    crate::log::warn!("xhci", "USB device slot={slot} port={port} did not yield a supported HID interface");
                    self.disable_slot(slot);
                }
            }
        }
        (keyboards, mice)
    }

    /// Consumes one interrupt-IN completion. Command and control transfers can
    /// interrupt a hotplug scan; the event must still be decoded and its
    /// pending flag cleared before the endpoint is re-armed.
    fn handle_transfer(&mut self, event: [u32; 4]) {
        let slot = (event[3] >> 24) as u8;
        let endpoint = ((event[3] >> 16) & 0x1f) as u8;
        let code = event[2] >> 24;
        let length = (event[2] & 0x00ff_ffff) as usize;
        let Some(index) = self.devices.iter().position(|device| device.slot == slot && device.ep_dci == endpoint) else {
            return;
        };
        if !self.devices[index].pending {
            return;
        }
        self.devices[index].pending = false;
        crate::log::info!("xhci", "interrupt event slot={slot} endpoint={endpoint} completion={code} residual={length}");
        if code != COMPLETION_SUCCESS && code != COMPLETION_SHORT_PACKET {
            self.devices[index].alive = false;
            crate::log::error!("xhci", "interrupt transfer failed slot={slot} endpoint={endpoint} completion={code}; releasing input");
            self.devices[index].release_inputs();
            return;
        }
        let report_length = self.devices[index].report_len;
        let buffer = self.devices[index].report_buffer;
        let mut report = [0u8; 64];
        // The xHCI Transfer Event length is the *residual* (requested length
        // minus bytes transferred), not the actual length. A full 8-byte boot
        // report therefore reports residual 0.
        let residual = length.min(report_length);
        let count = report_length.saturating_sub(residual).min(report.len());
        // SAFETY: the controller completed an IN transfer into this device's
        // owned report buffer.
        unsafe { core::ptr::copy_nonoverlapping(self.dma.ptr(buffer), report.as_mut_ptr(), count) };
        self.devices[index].decode(&report[..count]);
    }

    fn poll(&mut self) {
        // A directly attached device can be removed at any time. Release all
        // keys/buttons before dropping the slot so a disconnect cannot leave
        // the desktop with a stuck key or mouse button.
        let mut index = 0usize;
        while index < self.devices.len() {
            let port = self.devices[index].port;
            if self.devices[index].alive && self.portsc(port) & PORTSC_CCS == 0 {
                let mut device = self.devices.remove(index);
                device.alive = false;
                device.configured = false;
                device.release_inputs();
                self.disable_slot(device.slot);
                crate::log::warn!("xhci", "device disconnected slot={} port={}; input released", device.slot, port);
                continue;
            }
            index += 1;
        }
        let now = crate::time::uptime_ms();
        if now.saturating_sub(self.last_scan) >= 2_000 {
            self.last_scan = now;
            let (keyboards, mice) = self.scan_ports();
            if keyboards + mice > 0 {
                crate::log::info!("xhci", "hotplug scan: keyboard={keyboards} mouse={mice}");
            }
        }
        let mut drained = 0usize;
        while let Some(event) = self.event_now() {
            drained += 1;
            if drained >= 64 {
                break;
            }
            if (event[3] >> 10) & 0x3f == TRB_TRANSFER {
                self.handle_transfer(event);
            }
        }
        // Drop endpoints that failed a transfer. Their slot is disabled after
        // the event loop so no command transfer is nested inside event handling.
        let mut index = 0usize;
        while index < self.devices.len() {
            if !self.devices[index].alive {
                let device = self.devices.remove(index);
                if device.configured {
                    self.disable_slot(device.slot);
                }
                crate::log::warn!("xhci", "removed failed HID slot={} port={}", device.slot, device.port);
                continue;
            }
            index += 1;
        }
        for index in 0..self.devices.len() {
            self.arm_interrupt(index);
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
    if !bounds::xhci_layout_ok(caplength, max_slots, max_ports, rtsoff, dboff, BAR_BYTES) {
        crate::log::error!(
            "xhci",
            "controller {} reports capability windows outside BAR0 (caplength={caplength} rtsoff={rtsoff:#x} dboff={dboff:#x} ports={max_ports} slots={max_slots}); rejecting controller",
            address.location()
        );
        return None;
    }
    let operational = caplength;
    let runtime = rtsoff;
    let event_ring = dma.physical().as_u64() + DMA_EVENT_RING as u64;
    // SAFETY: ERST is inside the owned DMA arena.
    unsafe {
        write_volatile(dma.ptr(DMA_ERST).cast::<u32>(), event_ring as u32);
        write_volatile(dma.ptr(DMA_ERST + 4).cast::<u32>(), (event_ring >> 32) as u32);
        write_volatile(dma.ptr(DMA_ERST + 8).cast::<u32>(), 64);
    }
    let mut controller = Controller {
        address: device.address,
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
        devices: Vec::new(),
        screen: None,
        last_scan: 0,
        _device_claim: device_claim,
        _bar_claim: bar_claim,
    };
    if controller.reset().is_err() {
        crate::log::error!("xhci", "controller {} reset/start failed", address.location());
        return None;
    }
    crate::log::info!(
        "xhci",
        "controller {} BAR0={base:#x} ports={} slots={} caplength={caplength} rtsoff={rtsoff:#x} dboff={dboff:#x} hccparams1={hccparams1:#x}; capability windows validated; running",
        address.location(),
        max_ports,
        max_slots
    );
    Some(controller)
}

fn parse_hid_config(bytes: &[u8]) -> Option<ParsedConfig> {
    if bytes.len() < 9 || bytes[1] != 2 {
        return None;
    }
    let total = usize::from(u16::from_le_bytes([bytes[2], bytes[3]]));
    if total < 9 || total > bytes.len() {
        return None;
    }
    let config_value = bytes[5];
    let mut offset = 0usize;
    let mut interface = None;
    let mut interface_hid = false;
    let mut interface_class = 0u8;
    let mut interface_subclass = 0u8;
    let mut protocol = 0u8;
    let mut report_length = 0u16;
    while offset + 2 <= total {
        let length = usize::from(bytes[offset]);
        let kind = bytes[offset + 1];
        if length < 2 || offset + length > total {
            return None;
        }
        match kind {
            4 if length >= 9 => {
                interface_class = bytes[offset + 5];
                interface_subclass = bytes[offset + 6];
                protocol = bytes[offset + 7];
                interface = Some(bytes[offset + 2]);
                interface_hid = interface_class == 3 && interface_subclass == 1 && matches!(protocol, 1 | 2);
                report_length = 0;
            }
            5 if length >= 7 && interface_hid => {
                let endpoint = bytes[offset + 2];
                let attributes = bytes[offset + 3];
                let max_packet = u16::from_le_bytes([bytes[offset + 4], bytes[offset + 5]]) & 0x7ff;
                let interval = bytes[offset + 6];
                if endpoint & 0x80 != 0 && attributes & 0x03 == 0x03 && (1..=1024).contains(&max_packet) {
                    return Some(ParsedConfig {
                        kind: if protocol == 2 { HidKind::Mouse } else { HidKind::Keyboard },
                        interface: interface?,
                        interface_class,
                        interface_subclass,
                        interface_protocol: protocol,
                        config_value,
                        endpoint,
                        max_packet,
                        interval,
                        report_length,
                    });
                }
            }
            0x21 if length >= 9 && interface_hid => {
                report_length = u16::from_le_bytes([bytes[offset + 7], bytes[offset + 8]]);
            }
            _ => {}
        }
        offset += length;
    }
    None
}

fn usage_key(usage: u8) -> Option<Key> {
    Some(match usage {
        0x04 => Key::A,
        0x05 => Key::B,
        0x06 => Key::C,
        0x07 => Key::D,
        0x08 => Key::E,
        0x09 => Key::F,
        0x0a => Key::G,
        0x0b => Key::H,
        0x0c => Key::I,
        0x0d => Key::J,
        0x0e => Key::K,
        0x0f => Key::L,
        0x10 => Key::M,
        0x11 => Key::N,
        0x12 => Key::O,
        0x13 => Key::P,
        0x14 => Key::Q,
        0x15 => Key::R,
        0x16 => Key::S,
        0x17 => Key::T,
        0x18 => Key::U,
        0x19 => Key::V,
        0x1a => Key::W,
        0x1b => Key::X,
        0x1c => Key::Y,
        0x1d => Key::Z,
        0x1e => Key::Digit1,
        0x1f => Key::Digit2,
        0x20 => Key::Digit3,
        0x21 => Key::Digit4,
        0x22 => Key::Digit5,
        0x23 => Key::Digit6,
        0x24 => Key::Digit7,
        0x25 => Key::Digit8,
        0x26 => Key::Digit9,
        0x27 => Key::Digit0,
        0x28 => Key::Enter,
        0x29 => Key::Escape,
        0x2a => Key::Backspace,
        0x2b => Key::Tab,
        0x2c => Key::Space,
        0x2d => Key::Minus,
        0x2e => Key::Equal,
        0x2f => Key::LeftBracket,
        0x30 => Key::RightBracket,
        0x31 => Key::Backslash,
        0x33 => Key::Semicolon,
        0x34 => Key::Apostrophe,
        0x35 => Key::Grave,
        0x36 => Key::Comma,
        0x37 => Key::Period,
        0x38 => Key::Slash,
        0x39 => Key::CapsLock,
        0x3a => Key::F1,
        0x3b => Key::F2,
        0x3c => Key::F3,
        0x3d => Key::F4,
        0x3e => Key::F5,
        0x3f => Key::F6,
        0x40 => Key::F7,
        0x41 => Key::F8,
        0x42 => Key::F9,
        0x43 => Key::F10,
        0x44 => Key::F11,
        0x45 => Key::F12,
        0x46 => Key::PrintScreen,
        0x47 => Key::ScrollLock,
        0x49 => Key::Insert,
        0x4a => Key::Home,
        0x4b => Key::PageUp,
        0x4c => Key::Delete,
        0x4d => Key::End,
        0x4e => Key::PageDown,
        0x4f => Key::Right,
        0x50 => Key::Left,
        0x51 => Key::Down,
        0x52 => Key::Up,
        0x53 => Key::NumLock,
        0x54 => Key::KeypadSlash,
        0x55 => Key::KeypadStar,
        0x56 => Key::KeypadMinus,
        0x57 => Key::KeypadPlus,
        0x58 => Key::KeypadEnter,
        0x59 => Key::Keypad1,
        0x5a => Key::Keypad2,
        0x5b => Key::Keypad3,
        0x5c => Key::Keypad4,
        0x5d => Key::Keypad5,
        0x5e => Key::Keypad6,
        0x5f => Key::Keypad7,
        0x60 => Key::Keypad8,
        0x61 => Key::Keypad9,
        0x62 => Key::Keypad0,
        0x63 => Key::KeypadDot,
        _ => return None,
    })
}

/// Initializes the first xHCI controller found by PCI enumeration. Every
/// connected direct-attached keyboard/mouse is enumerated through real control
/// transfers and configured for interrupt-IN polling.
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
            let (keyboards, mice) = controller.scan_ports();
            controller.poll();
            crate::sysinfo::record_selftest(
                "xhci",
                &format!(
                    "ports={} slots={} controller=ready usb_hid={}",
                    controller.max_ports,
                    controller.max_slots,
                    if controller.devices.is_empty() { "no" } else { "polling" }
                ),
            );
            *CONTROLLER.lock() = Some(controller);
            if keyboards + mice == 0 {
                crate::log::warn!("xhci", "controller initialized, but no supported USB HID device enumerated");
            } else {
                crate::log::info!("xhci", "USB HID ready: {} keyboard(s), {} mouse/mice", keyboards, mice);
            }
            return;
        }
    }
}

/// Polls xHCI transfer events and re-arms interrupt-IN endpoints. Called by the
/// desktop loop; no controller interrupt is used.
pub fn poll() {
    if let Some(controller) = CONTROLLER.lock().as_mut() {
        controller.poll();
    }
}

/// Updates relative USB pointer bounds after the framebuffer size is known.
pub fn set_screen_bounds(width: i32, height: i32) {
    if let Some(controller) = CONTROLLER.lock().as_mut() {
        controller.screen = Some((width, height));
        for device in &mut controller.devices {
            if device.kind == HidKind::Mouse {
                device.pointer = Some(Pointer::new(width, height));
            }
        }
    }
}

pub fn set_pointer_speed(speed: i32) {
    if let Some(controller) = CONTROLLER.lock().as_mut() {
        for device in &mut controller.devices {
            if let Some(pointer) = device.pointer.as_mut() {
                pointer.set_speed(speed);
            }
        }
    }
}

/// Compact USB input inventory for the System panel.
pub fn summary() -> String {
    let guard = CONTROLLER.lock();
    let Some(controller) = guard.as_ref() else { return String::from("no xHCI controller") };
    let keyboards = controller.devices.iter().filter(|device| device.kind == HidKind::Keyboard && device.alive).count();
    let mice = controller.devices.iter().filter(|device| device.kind == HidKind::Mouse && device.alive).count();
    if keyboards + mice == 0 {
        return format!("xHCI ready, {} port(s), no supported HID input", controller.max_ports);
    }
    format!(
        "xHCI ready, {} HID device(s): keyboard {}, mouse {}",
        keyboards + mice,
        if keyboards > 0 { "ready" } else { "absent" },
        if mice > 0 { "ready" } else { "absent" }
    )
}

/// `/sys/usb` inventory and explicit operational status.
pub fn report_text() -> String {
    let guard = CONTROLLER.lock();
    let Some(controller) = guard.as_ref() else {
        return String::from("xhci: not present or not initialized\nusb_hid=unavailable\n");
    };
    let keyboard = controller.devices.iter().filter(|device| device.kind == HidKind::Keyboard && device.alive).count();
    let mouse = controller.devices.iter().filter(|device| device.kind == HidKind::Mouse && device.alive).count();
    let mut out = format!(
        "xhci: ready\ncontroller={:04x}:{:02x}:{:02x}.{}\nports={}\nslots={}\nusb_hid={}\nusb_keyboard={}\nusb_mouse={}\ndevices={}\n",
        controller.address.segment,
        controller.address.bus,
        controller.address.device,
        controller.address.function,
        controller.max_ports,
        controller.max_slots,
        if keyboard + mouse == 0 { "idle" } else { "polling" },
        if keyboard == 0 { "absent" } else { "ready" },
        if mouse == 0 { "absent" } else { "ready" },
        controller.devices.len()
    );
    for port in 1..=controller.max_ports {
        let status = controller.portsc(port);
        out.push_str(&format!(
            "port={port} connected={} enabled={} speed={} pls={}\n",
            status & PORTSC_CCS != 0,
            status & PORTSC_PED != 0,
            (status & PORTSC_SPEED) >> 10,
            (status & PORTSC_PLS) >> 5
        ));
    }
    for device in &controller.devices {
        out.push_str(&format!(
            "device slot={} port={} vendor={:04x} product={:04x} class=hid interface={} endpoint={:#04x} dci={} driver=stoat-usb-hid kind={} report={} status={}\n",
            device.slot,
            device.port,
            device.vendor,
            device.product,
            device.interface,
            device.endpoint,
            device.ep_dci,
            match device.kind {
                HidKind::Keyboard => "keyboard",
                HidKind::Mouse => "mouse",
            },
            device.report_len,
            if device.alive && device.configured { "ready" } else { "failed" }
        ));
    }
    out
}
