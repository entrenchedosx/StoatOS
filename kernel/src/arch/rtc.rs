//! CMOS real-time clock: wall-clock date and time (UTC as set by the firmware).

use tiger_util::datetime::DateTime;
use x86_64::instructions::port::Port;

use crate::sync::SpinLock;

const INDEX: u16 = 0x70;
const DATA: u16 = 0x71;

const REG_SECONDS: u8 = 0x00;
const REG_MINUTES: u8 = 0x02;
const REG_HOURS: u8 = 0x04;
const REG_DAY: u8 = 0x07;
const REG_MONTH: u8 = 0x08;
const REG_YEAR: u8 = 0x09;
const REG_STATUS_A: u8 = 0x0A;
const REG_STATUS_B: u8 = 0x0B;

const STATUS_A_UPDATE_IN_PROGRESS: u8 = 1 << 7;
const STATUS_B_24_HOUR: u8 = 1 << 1;
const STATUS_B_BINARY: u8 = 1 << 2;
const HOUR_PM_BIT: u8 = 1 << 7;

/// The index/data port pair is a shared two-step protocol.
static CMOS: SpinLock<()> = SpinLock::new("cmos", ());

fn read_register(reg: u8) -> u8 {
    // SAFETY: CMOS index/data ports are only touched under the CMOS lock by
    // this module; bit 7 of the index (NMI disable) stays clear, so NMIs are
    // left enabled.
    unsafe {
        Port::<u8>::new(INDEX).write(reg & 0x7F);
        Port::<u8>::new(DATA).read()
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
struct RawTime {
    second: u8,
    minute: u8,
    hour: u8,
    day: u8,
    month: u8,
    year: u8,
}

fn read_raw() -> RawTime {
    RawTime {
        second: read_register(REG_SECONDS),
        minute: read_register(REG_MINUTES),
        hour: read_register(REG_HOURS),
        day: read_register(REG_DAY),
        month: read_register(REG_MONTH),
        year: read_register(REG_YEAR),
    }
}

fn bcd(value: u8) -> u8 {
    (value & 0x0F) + (value >> 4) * 10
}

/// Reads the current date and time.
///
/// Returns `None` if the clock contents do not form a valid date (a dead CMOS
/// battery commonly yields garbage). The two-digit year is interpreted as 20xx.
pub fn read() -> Option<DateTime> {
    let _guard = CMOS.lock();

    // Wait out an in-progress update, then read until two reads agree so a
    // rollover between register reads cannot produce a torn timestamp.
    let mut spins = 0u32;
    while read_register(REG_STATUS_A) & STATUS_A_UPDATE_IN_PROGRESS != 0 {
        spins += 1;
        if spins > 1_000_000 {
            return None;
        }
    }
    let mut last = read_raw();
    for _ in 0..8 {
        let again = read_raw();
        if again == last {
            break;
        }
        last = again;
    }
    let status_b = read_register(REG_STATUS_B);

    let binary = status_b & STATUS_B_BINARY != 0;
    let decode = |v: u8| if binary { v } else { bcd(v) };

    let pm = last.hour & HOUR_PM_BIT != 0;
    let mut hour = decode(last.hour & !HOUR_PM_BIT);
    if status_b & STATUS_B_24_HOUR == 0 {
        // 12-hour mode: 12 AM is hour 0, 12 PM is hour 12.
        hour %= 12;
        if pm {
            hour += 12;
        }
    }

    let time = DateTime {
        year: 2000 + u16::from(decode(last.year)),
        month: decode(last.month),
        day: decode(last.day),
        hour,
        minute: decode(last.minute),
        second: decode(last.second),
    };
    time.is_valid().then_some(time)
}
