//! 16550-compatible UART on COM1, used for kernel logging and debug output.

use core::sync::atomic::{AtomicBool, Ordering};

use x86_64::instructions::port::Port;

const COM1: u16 = 0x3F8;

/// Register offsets from the UART base port.
const DATA: u16 = 0; // THR/RBR (DLAB=0), divisor low (DLAB=1)
const INT_ENABLE: u16 = 1; // IER, divisor high (DLAB=1)
const FIFO_CTRL: u16 = 2;
const LINE_CTRL: u16 = 3;
const MODEM_CTRL: u16 = 4;
const LINE_STATUS: u16 = 5;
const SCRATCH: u16 = 7;

const LSR_TX_EMPTY: u8 = 1 << 5;

/// Upper bound on polling iterations per byte so a missing or wedged UART can
/// never hang the kernel.
const TX_SPIN_LIMIT: u32 = 200_000;

static PRESENT: AtomicBool = AtomicBool::new(false);

fn read(reg: u16) -> u8 {
    // SAFETY: reading a 16550 register has no memory-safety implications.
    unsafe { Port::<u8>::new(COM1 + reg).read() }
}

fn write(reg: u16, value: u8) {
    // SAFETY: writing 16550 registers only affects the serial device.
    unsafe { Port::<u8>::new(COM1 + reg).write(value) }
}

/// Initialises COM1 at 115200 baud, 8N1, FIFOs enabled, interrupts off.
///
/// Returns `false` (and silences all later output) if no UART responds.
pub fn init() -> bool {
    // Probe: the scratch register must hold a written value.
    write(SCRATCH, 0xA5);
    if read(SCRATCH) != 0xA5 {
        return false;
    }
    write(INT_ENABLE, 0x00); // no UART interrupts; we poll
    write(LINE_CTRL, 0x80); // DLAB on
    write(DATA, 0x01); // divisor 1 -> 115200 baud
    write(INT_ENABLE, 0x00);
    write(LINE_CTRL, 0x03); // 8 bits, no parity, one stop bit
    write(FIFO_CTRL, 0xC7); // enable + clear FIFOs, 14-byte threshold
    write(MODEM_CTRL, 0x03); // DTR + RTS (OUT2 stays low: IRQ line unused)
    PRESENT.store(true, Ordering::Release);
    true
}

/// Whether a UART was detected during [`init`].
pub fn is_present() -> bool {
    PRESENT.load(Ordering::Acquire)
}

/// Writes one byte, translating `\n` to `\r\n`. Drops the byte on timeout.
pub fn write_byte(byte: u8) {
    if !is_present() {
        return;
    }
    if byte == b'\n' {
        write_raw(b'\r');
    }
    write_raw(byte);
}

fn write_raw(byte: u8) {
    for _ in 0..TX_SPIN_LIMIT {
        if read(LINE_STATUS) & LSR_TX_EMPTY != 0 {
            write(DATA, byte);
            return;
        }
        core::hint::spin_loop();
    }
}

/// Writes raw bytes to the serial port, translating `\n` to `\r\n`.
pub fn write_bytes(bytes: &[u8]) {
    for &byte in bytes {
        write_byte(byte);
    }
}
