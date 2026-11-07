//! Scheduling-latency probe: sleeps for one millisecond over and over and
//! records how late each wake-up is. Run alongside heavy disk I/O it shows
//! whether other processes keep being scheduled. Prints its figures when its
//! parent sends it a line on standard input.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use tiger_rt as rt;

rt::entry!(main);

fn main() -> ! {
    let mut input = [0u8; 16];
    let (mut wakeups, mut max_gap, mut total_gap) = (0u64, 0usize, 0u64);
    let start = rt::time_ms();
    loop {
        let before = rt::time_ms();
        if rt::sleep(1).is_err() {
            rt::exit(2);
        }
        let gap = rt::time_ms().saturating_sub(before);
        wakeups += 1;
        total_gap += gap as u64;
        max_gap = max_gap.max(gap);
        if rt::read_input(&mut input).is_ok() {
            let elapsed = rt::time_ms().saturating_sub(start);
            rt::print(&format!(
                "tick-probe result wakeups={wakeups} elapsed_ms={elapsed} max_gap_ms={max_gap} mean_gap_ms_x10={}\n",
                total_gap * 10 / wakeups.max(1)
            ));
            rt::exit(0);
        }
    }
}
