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

const CHANNEL2: u16 = 0x42;
const GATE_CONTROL: u16 = 0x61;
/// Channel 2, lobyte/hibyte, mode 0 (interrupt on terminal count), binary.
const CMD_CH2_ONE_SHOT: u8 = 0xB0;
const CH2_GATE: u8 = 1 << 0;
const CH2_SPEAKER: u8 = 1 << 1;
const CH2_OUT: u8 = 1 << 5;

/// Busy-waits for `count` input-clock periods of the PIT using channel 2 in
/// one-shot mode, independent of the system tick and of interrupt state.
/// Returns false if the timer never reached terminal count (no such device),
/// after a bounded number of polls.
pub fn busy_wait_ticks(count: u16) -> bool {
    // SAFETY: channel 2 and its gate are a private timing source; the speaker
    // output bit is forced off and the original gate register is restored.
    unsafe {
        let mut control = Port::<u8>::new(GATE_CONTROL);
        let saved = control.read();
        control.write(saved & !(CH2_GATE | CH2_SPEAKER));
        Port::<u8>::new(COMMAND).write(CMD_CH2_ONE_SHOT);
        let mut data = Port::<u8>::new(CHANNEL2);
        data.write((count & 0xFF) as u8);
        data.write((count >> 8) as u8);
        control.write((saved & !CH2_SPEAKER) | CH2_GATE);
        let mut reached = false;
        for _ in 0..50_000_000u32 {
            if control.read() & CH2_OUT != 0 {
                reached = true;
                break;
            }
            core::hint::spin_loop();
        }
        control.write(saved);
        reached
    }
}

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
