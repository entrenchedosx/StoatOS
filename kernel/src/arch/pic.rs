//! Legacy 8259A Programmable Interrupt Controller pair.
//!
//! TigerOS drives the PS/2 devices and the PIT through the PIC. Limine leaves
//! every IRQ masked; this module remaps the vectors away from the CPU exception
//! range, unmasks lines on request and acknowledges interrupts.

use x86_64::instructions::port::Port;

use crate::sync::SpinLock;

/// First vector used by the PICs (IRQ0 -> 0x20 ... IRQ15 -> 0x2F).
pub const IRQ_BASE: u8 = 0x20;

const MASTER_CMD: u16 = 0x20;
const MASTER_DATA: u16 = 0x21;
const SLAVE_CMD: u16 = 0xA0;
const SLAVE_DATA: u16 = 0xA1;

const ICW1_INIT: u8 = 0x10;
const ICW1_ICW4: u8 = 0x01;
const ICW4_8086: u8 = 0x01;
const CMD_EOI: u8 = 0x20;
const CMD_READ_ISR: u8 = 0x0B;

/// IRQ line the slave PIC is cascaded onto.
const CASCADE_IRQ: u8 = 2;

struct Pics {
    master_mask: u8,
    slave_mask: u8,
}

static PICS: SpinLock<Pics> = SpinLock::new("pic", Pics { master_mask: 0xFF, slave_mask: 0xFF });

fn outb(port: u16, value: u8) {
    // SAFETY: the 8259 command/data ports only affect the interrupt controller.
    unsafe { Port::<u8>::new(port).write(value) }
}

fn inb(port: u16) -> u8 {
    // SAFETY: reading 8259 ports has no memory-safety implications.
    unsafe { Port::<u8>::new(port).read() }
}

/// Short delay for slow legacy chips: a write to the unused POST port.
fn io_wait() {
    outb(0x80, 0);
}

/// Remaps the PICs to [`IRQ_BASE`] and masks every line except the cascade.
pub fn init() {
    let mut pics = PICS.lock();
    outb(MASTER_CMD, ICW1_INIT | ICW1_ICW4);
    io_wait();
    outb(SLAVE_CMD, ICW1_INIT | ICW1_ICW4);
    io_wait();
    outb(MASTER_DATA, IRQ_BASE); // ICW2: vector offsets
    io_wait();
    outb(SLAVE_DATA, IRQ_BASE + 8);
    io_wait();
    outb(MASTER_DATA, 1 << CASCADE_IRQ); // ICW3: slave on IRQ2
    io_wait();
    outb(SLAVE_DATA, CASCADE_IRQ); // ICW3: slave cascade identity
    io_wait();
    outb(MASTER_DATA, ICW4_8086);
    io_wait();
    outb(SLAVE_DATA, ICW4_8086);
    io_wait();

    pics.master_mask = !(1 << CASCADE_IRQ);
    pics.slave_mask = 0xFF;
    outb(MASTER_DATA, pics.master_mask);
    outb(SLAVE_DATA, pics.slave_mask);
}

/// Masks or unmasks one IRQ line (0-15).
pub fn set_masked(irq: u8, masked: bool) {
    assert!(irq < 16, "invalid IRQ {irq}");
    let mut pics = PICS.lock();
    let (mask, port, line) = if irq < 8 {
        (&mut pics.master_mask, MASTER_DATA, irq)
    } else {
        (&mut pics.slave_mask, SLAVE_DATA, irq - 8)
    };
    if masked {
        *mask |= 1 << line;
    } else {
        *mask &= !(1 << line);
    }
    let value = *mask;
    outb(port, value);
}

/// Acknowledges the end of an interrupt on `irq`.
pub fn end_of_interrupt(irq: u8) {
    if irq >= 8 {
        outb(SLAVE_CMD, CMD_EOI);
    }
    outb(MASTER_CMD, CMD_EOI);
}

/// Detects a spurious IRQ 7 or 15 (raised by the PIC when a request vanished
/// before it was serviced). A spurious interrupt must not be acknowledged on
/// the PIC that raised it; for IRQ 15 the master still needs an EOI because it
/// saw the cascade line fire.
pub fn is_spurious(irq: u8) -> bool {
    match irq {
        7 => {
            outb(MASTER_CMD, CMD_READ_ISR);
            inb(MASTER_CMD) & 0x80 == 0
        }
        15 => {
            outb(SLAVE_CMD, CMD_READ_ISR);
            if inb(SLAVE_CMD) & 0x80 == 0 {
                outb(MASTER_CMD, CMD_EOI);
                true
            } else {
                false
            }
        }
        _ => false,
    }
}
