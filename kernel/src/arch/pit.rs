//! 8253/8254 Programmable Interval Timer, channel 0: the system tick source.

use x86_64::instructions::port::Port;

/// Input clock of the PIT in hertz.
pub const BASE_HZ: u64 = 1_193_182;

/// Reload value giving a tick rate of ~1000.15 Hz (1 ms resolution).
pub const RELOAD: u16 = 1193;

const CHANNEL0: u16 = 0x40;
const COMMAND: u16 = 0x43;

/// Channel 0, access lobyte/hibyte, mode 2 (rate generator), binary counting.
const CMD_CH0_RATE_GENERATOR: u8 = 0x34;

/// Programs channel 0 to fire IRQ 0 at the rate defined by [`RELOAD`].
pub fn init() {
    // SAFETY: these ports belong to the PIT; programming it only affects timing.
    unsafe {
        Port::<u8>::new(COMMAND).write(CMD_CH0_RATE_GENERATOR);
        let mut data = Port::<u8>::new(CHANNEL0);
        data.write((RELOAD & 0xFF) as u8);
        data.write((RELOAD >> 8) as u8);
    }
}
