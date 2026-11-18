//! Intel 82801AA AC'97 audio output, over the native PCI I/O transport.
//!
//! The codec is programmed for 48 kHz, signed 16-bit, two channels — the one
//! format every AC'97 emulation opens at reset — and driven through the bus
//! master's PCM-out engine: a 32-entry buffer descriptor list, each entry
//! pointing at one 4 KiB chunk of a single physically contiguous DMA arena.
//! That is 32 768 frames, 683 ms at 48 kHz, which is deep enough that the
//! driver only has to refill completed chunks a few dozen times a second.
//!
//! Refilling runs from the timer tick, not from an interrupt handler of our
//! own: the engine has no per-chunk interrupt wired up here, and the snapshot
//! of "which descriptor is playing" is one port read. The work per refill is a
//! single 4 KiB copy out of the system mixer plus two descriptor stores, so it
//! is bounded and does not allocate.
//!
//! Every register access here follows the AC'97 2.3 layout and was checked
//! against QEMU's emulation of the device: `PO_BDBAR` at NABM+0x10, the current
//! index at +0x14, last valid index at +0x15 (writing it also resumes a halted
//! engine), status at +0x16, position at +0x18 and the run bit at +0x1B; a
//! descriptor is 8 bytes, an address followed by a control word whose low 16
//! bits are the length **in 16-bit samples**, bit 31 "interrupt on completion"
//! and bit 30 "buffer underrun policy". The mixer pins the PCM rate at 48 kHz.
//!
//! Real hardware programs the extended-rate registers through the two-step
//! `EAMC`/`EAD` protocol; this driver writes the index directly, which is what
//! the emulated codec accepts. That limitation is recorded in docs/AUDIO.md.

use core::ptr::write_volatile;
use core::sync::atomic::{AtomicBool, Ordering};
use x86_64::instructions::port::Port;

use crate::pci::{self, Address, Claim};
use crate::sync::SpinLock;

/// The QEMU/Intel 82801AA AC'97 function.
const VENDOR_INTEL: u16 = 0x8086;
const DEVICE_AC97: u16 = 0x2415;

/// Descriptors in the bus-master ring. `LVI` is a five-bit field, so the list is
/// capped at 32 entries: this is also the machine's tolerance to a late refill
/// (341 ms of audio, which absorbs a scheduler delay without a gap).
const DESCRIPTORS: usize = 32;
/// Frames per descriptor: 10.7 ms at 48 kHz.
const CHUNK_FRAMES: usize = 512;
const CHUNK_BYTES: usize = CHUNK_FRAMES * 4;
/// Length field: 16-bit samples, two per frame.
const CHUNK_SAMPLES: u32 = (CHUNK_FRAMES * 2) as u32;
/// The descriptor list is page aligned at the start of the arena.
const BDL_OFFSET: usize = 0;
const DATA_OFFSET: usize = 4096;
const PAGES: usize = (DATA_OFFSET + DESCRIPTORS * CHUNK_BYTES).div_ceil(4096);

// Native audio mixer (BAR0).
const NAM_RESET: u16 = 0x00;
const NAM_MASTER_VOLUME: u16 = 0x02;
const NAM_PCM_OUT_VOLUME: u16 = 0x18;
const NAM_VENDOR_ID1: u16 = 0x7c;
const NAM_VENDOR_ID2: u16 = 0x7e;

// Native audio bus master (BAR1), PCM-out group.
const NABM_PO_BDBAR: u16 = 0x10;
const NABM_PO_CIV: u16 = 0x14;
const NABM_PO_LVI: u16 = 0x15;
const NABM_PO_SR: u16 = 0x16;
const NABM_PO_CR: u16 = 0x1b;
const NABM_GLOB_CNT: u16 = 0x2c;

/// Status bits that are write-one-to-clear.
const SR_FIFOE: u16 = 1 << 4;
const SR_BCIS: u16 = 1 << 3;
const SR_LVBCI: u16 = 1 << 2;
const SR_DCH: u16 = 1;
const CR_RPBM: u8 = 1;
const CR_RR: u8 = 2;
const BD_IOC: u32 = 1 << 31;
const BD_BUP: u32 = 1 << 30;

struct Device {
    nam: u16,
    nabm: u16,
    dma: crate::drivers::dma::DmaBuffer,
    /// Ownership of the function and both I/O BARs, released on drop.
    _device: Claim,
    _nam: Claim,
    _nabm: Claim,
    running: bool,
    /// Descriptor index last seen playing.
    head: u8,
    /// Chunks handed to the engine.
    chunks: u64,
    /// Refills that ran out of mixed audio.
    starved: u64,
    /// Times the engine stopped and had to be restarted.
    restarts: u64,
    /// FIFO errors reported by the engine.
    errors: u64,
    /// Consecutive chunks the mixer could not supply: when this reaches
    /// [`IDLE_CHUNKS`] the engine is stopped instead of playing silence forever.
    idle: u32,
}

/// Chunks of silence after which the engine is stopped (about 0.7 s at 48 kHz).
const IDLE_CHUNKS: u32 = 64;

static DEVICE: SpinLock<Option<Device>> = SpinLock::new("ac97", None);
/// Set once the timer tick should start servicing the device.
static ACTIVE: AtomicBool = AtomicBool::new(false);

/* ---------------------------------------------------------- PCI access */

fn config_address(address: Address, register: u8) -> u32 {
    0x8000_0000 | (address.bus as u32) << 16 | (address.device as u32) << 11 | (address.function as u32) << 8 | (register as u32 & !3)
}

fn config_read32(address: Address, register: u8) -> u32 {
    // SAFETY: CF8/CFC are the standard PCI configuration mechanism; the probe
    // runs once, on the boot CPU, before any other user of the pair.
    unsafe {
        Port::<u32>::new(0xcf8).write(config_address(address, register));
        Port::<u32>::new(0xcfc).read()
    }
}

fn config_read16(address: Address, register: u8) -> u16 {
    (config_read32(address, register) >> ((register & 2) * 8)) as u16
}

fn config_write32(address: Address, register: u8, value: u32) {
    // SAFETY: as for config_read32.
    unsafe {
        Port::<u32>::new(0xcf8).write(config_address(address, register));
        Port::<u32>::new(0xcfc).write(value);
    }
}

/// Finds the AC'97 function on bus 0. QEMU puts it there on both `pc` and
/// `q35`, and a full PCI walk is the enumeration layer's job, not a driver's.
fn find() -> Option<Address> {
    for device in 0..32u8 {
        for function in 0..8u8 {
            let address = Address { segment: 0, bus: 0, device, function };
            if config_read16(address, 0x00) == 0xffff {
                // A missing function means the rest of a single-function slot
                // is absent too.
                if function == 0 {
                    break;
                }
                continue;
            }
            if config_read16(address, 0x00) == VENDOR_INTEL && config_read16(address, 0x02) == DEVICE_AC97 {
                return Some(address);
            }
        }
    }
    None
}

/* --------------------------------------------------------- port helpers */

fn r16(io: u16) -> u16 {
    // SAFETY: `io` is a validated I/O BAR offset of the claimed function.
    unsafe { Port::<u16>::new(io).read() }
}

fn w16(io: u16, value: u16) {
    // SAFETY: as for r16; the caller supplies a value the codec accepts.
    unsafe { Port::<u16>::new(io).write(value) }
}

fn r8(io: u16) -> u8 {
    // SAFETY: as for r16.
    unsafe { Port::<u8>::new(io).read() }
}

fn w8(io: u16, value: u8) {
    // SAFETY: as for r16.
    unsafe { Port::<u8>::new(io).write(value) }
}

fn w32(io: u16, value: u32) {
    // SAFETY: as for r16.
    unsafe { Port::<u32>::new(io).write(value) }
}

impl Device {
    fn descriptor(&self, index: usize) -> *mut u8 {
        self.dma.ptr(BDL_OFFSET + index * 8)
    }

    fn chunk(&self, index: usize) -> *mut u8 {
        self.dma.ptr(DATA_OFFSET + index * CHUNK_BYTES)
    }

    fn chunk_physical(&self, index: usize) -> u32 {
        (self.dma.physical().as_u64() + (DATA_OFFSET + index * CHUNK_BYTES) as u64) as u32
    }

    /// Fills one chunk from the mixer and publishes its descriptor. The engine
    /// must not be reading this descriptor when this runs: callers only refill
    /// chunks that have already been played.
    fn fill(&mut self, index: usize) {
        let from_mixer = {
            // SAFETY: the chunk lies inside our own DMA arena, is CHUNK_BYTES
            // long, and the engine is not reading it.
            let destination = unsafe { core::slice::from_raw_parts_mut(self.chunk(index), CHUNK_BYTES) };
            crate::audio::pull(destination)
        };
        let control = CHUNK_SAMPLES | BD_IOC | if index == DESCRIPTORS - 1 { BD_BUP } else { 0 };
        // SAFETY: the descriptor lies in the arena's first page and the engine
        // only reads it from the index it is told about.
        unsafe {
            write_volatile(self.descriptor(index).cast::<u32>(), self.chunk_physical(index));
            write_volatile(self.descriptor(index).cast::<u32>().add(1), control);
        }
        self.chunks += 1;
        if from_mixer < CHUNK_BYTES {
            self.starved += 1;
            self.idle += 1;
        } else {
            self.idle = 0;
        }
    }

    /// Fills the window from the start and returns how many chunks it published.
    fn fill_window(&mut self) -> usize {
        let queued = (crate::audio::RING_BYTES - crate::audio::space()) / crate::audio::FRAME_BYTES;
        let chunks = (queued / CHUNK_FRAMES).clamp(1, DESCRIPTORS);
        for index in 0..chunks {
            self.fill(index);
        }
        self.head = (chunks % DESCRIPTORS) as u8;
        chunks
    }

    /// Starts the engine over the part of the ring that holds real audio.
    ///
    /// Publishing all descriptors would push whatever the mixer is missing as
    /// silence, so a player that had queued only a few milliseconds would record
    /// a silent block before its first sample. Only the chunks that can be filled
    /// completely are published, and the last valid index stops the engine at the
    /// end of them.
    fn start(&mut self) {
        let chunks = self.fill_window();
        w32(self.nabm + NABM_PO_BDBAR, self.dma.physical().as_u64() as u32);
        w8(self.nabm + NABM_PO_LVI, (chunks - 1) as u8);
        w8(self.nabm + NABM_PO_CR, CR_RPBM);
        self.running = true;
        crate::log::info!(
            "ac97",
            "playback started: 48000 Hz stereo s16, {chunks} of {} descriptors of {} bytes ({} ms queued)",
            DESCRIPTORS,
            CHUNK_BYTES,
            chunks * CHUNK_FRAMES * 1000 / 48000
        );
    }
}

/* ------------------------------------------------------------- the probe */

/// Initialises the codec and the PCM-out engine. Does nothing when the machine
/// has no AC'97 function, which is the default for every image but the audio
/// one: no other driver is affected and the mixer simply reports no device.
pub fn init() {
    let Some(address) = find() else {
        crate::log::info!("ac97", "no AC'97 audio function on bus 0");
        return;
    };
    let Ok(device_claim) = pci::claim_device(address, "ac97") else {
        crate::log::warn!("ac97", "audio function {} is already claimed", address.location());
        return;
    };
    let (Ok(nam_claim), Ok(nabm_claim)) = (pci::claim_bar(address, 0, "ac97"), pci::claim_bar(address, 1, "ac97")) else {
        crate::log::warn!("ac97", "audio function {} has no usable I/O BARs", address.location());
        return;
    };
    let (bar0, bar1) = (config_read32(address, 0x10), config_read32(address, 0x14));
    if bar0 & 1 == 0 || bar1 & 1 == 0 || bar0 & !3 > 0xffc0 || bar1 & !3 > 0xffc0 {
        crate::log::warn!("ac97", "unexpected BAR types {bar0:#010x} {bar1:#010x}; not an I/O-mapped AC'97");
        return;
    }
    let (nam, nabm) = ((bar0 & !3) as u16, (bar1 & !3) as u16);
    // I/O space and bus mastering; the engine cannot fetch a descriptor without
    // the second bit. Keep the other command bits and clear the status half.
    config_write32(address, 0x04, ((config_read32(address, 0x04) & 0xffff) | 5) & !(1 << 10));

    // Reset the codec, then undo the reset's mute: AC'97 powers up with the
    // master output muted at 0x8000, which is the classic silent-driver bug.
    w16(nam + NAM_RESET, 0x0000);
    w16(nam + NAM_MASTER_VOLUME, 0x0000);
    w16(nam + NAM_PCM_OUT_VOLUME, 0x0000);
    w32(nabm + NABM_GLOB_CNT, 0x0000);
    let vendor = ((r16(nam + NAM_VENDOR_ID1) as u32) << 16) | r16(nam + NAM_VENDOR_ID2) as u32;
    let master = r16(nam + NAM_MASTER_VOLUME);
    if master & 0x8000 != 0 {
        crate::log::warn!("ac97", "codec still reports master mute after unmuting ({master:#06x})");
    }

    let Some(dma) = crate::drivers::dma::DmaBuffer::allocate_legacy(PAGES, 1) else {
        crate::log::error!("ac97", "no {PAGES}-page DMA arena below 4 GiB; audio disabled");
        return;
    };
    let mut device = Device {
        nam,
        nabm,
        dma,
        _device: device_claim,
        _nam: nam_claim,
        _nabm: nabm_claim,
        running: false,
        head: 0,
        chunks: 0,
        starved: 0,
        restarts: 0,
        errors: 0,
        idle: 0,
    };
    // Silence the arena and reset the engine's registers before programming it.
    // SAFETY: the arena is ours alone and no descriptor points into it yet.
    unsafe { core::ptr::write_bytes(device.dma.ptr(0), 0, PAGES * 4096) };
    w8(nabm + NABM_PO_CR, CR_RR);
    // Read the current index once so the first tick has a baseline.
    device.head = r8(nabm + NABM_PO_CIV) % DESCRIPTORS as u8;
    crate::log::info!(
        "ac97",
        "codec {vendor:#010x} at {} nam {nam:#06x} nabm {nabm:#06x}, master volume {master:#06x}, DMA {} KiB",
        address.location(),
        PAGES * 4
    );
    *DEVICE.lock() = Some(device);
    ACTIVE.store(true, Ordering::Release);
    crate::audio::mark_present();
}

/// Services the engine: refills what has been played, restarts it after an
/// underrun and records what went wrong. Called from the timer tick.
pub fn service() {
    if !ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    let mut guard = DEVICE.lock();
    let Some(device) = guard.as_mut() else { return };
    let status = r16(device.nabm + NABM_PO_SR);
    if status & SR_FIFOE != 0 {
        w16(device.nabm + NABM_PO_SR, SR_FIFOE | SR_BCIS | SR_LVBCI);
        device.errors += 1;
        crate::log::warn!("ac97", "PCM out FIFO error (status {status:#06x})");
    }
    // Buffer completion is write-one-to-clear; clearing it keeps the bit from
    // accumulating even though this driver does not use the interrupt.
    if status & (SR_BCIS | SR_LVBCI) != 0 {
        w16(device.nabm + NABM_PO_SR, SR_BCIS | SR_LVBCI);
    }
    if !device.running {
        // Wait for the mixer to hold enough audio that the engine can run for a
        // few tens of milliseconds without refilling: an engine started on an
        // almost empty ring stops again immediately, and every stop is a gap.
        if crate::audio::space() <= crate::audio::RING_BYTES - 4 * CHUNK_BYTES {
            device.start();
        }
        return;
    }
    // The engine stopped at the end of the list without being asked to.
    if status & SR_DCH != 0 {
        device.restarts += 1;
        // Refilling and moving the last valid index is the documented resume; the
        // base address and control register stay as they are.
        let chunks = device.fill_window();
        w8(device.nabm + NABM_PO_LVI, (chunks - 1) as u8);
        crate::log::warn!("ac97", "PCM out halted (ran out of queued audio); restarted");
        return;
    }
    let current = r8(device.nabm + NABM_PO_CIV) % DESCRIPTORS as u8;
    if current == device.head {
        return;
    }
    // Everything strictly behind the play head has finished: refill it, then
    // move the last valid index to the newest filled descriptor. The order
    // matters — the engine must never see an unfilled descriptor as valid.
    let mut index = device.head;
    while index != current {
        device.fill(index as usize);
        index = (index + 1) % DESCRIPTORS as u8;
    }
    w8(device.nabm + NABM_PO_LVI, (current + DESCRIPTORS as u8 - 1) % DESCRIPTORS as u8);
    device.head = current;
    // Nothing left to play: stop the engine rather than push silence through it
    // for the rest of the session. Starting again goes through `start`.
    if device.idle >= IDLE_CHUNKS {
        w8(device.nabm + NABM_PO_CR, 0);
        device.running = false;
        device.idle = 0;
        crate::log::info!("ac97", "output idle: engine stopped after {} chunks", device.chunks);
    }
}

/// One line of driver state for diagnostics.
pub fn status_text() -> alloc::string::String {
    let guard = DEVICE.lock();
    match guard.as_ref() {
        None => alloc::string::String::from("ac97: no device\n"),
        Some(device) => alloc::format!(
            "ac97: {} chunks, {} starved, {} restarts, {} fifo errors, {}, codec master volume {:#06x}, bar {:#06x}/{:#06x}\n",
            device.chunks,
            device.starved,
            device.restarts,
            device.errors,
            if device.running { "running" } else { "idle" },
            r16(device.nam + NAM_MASTER_VOLUME),
            device.nam,
            device.nabm
        ),
    }
}
