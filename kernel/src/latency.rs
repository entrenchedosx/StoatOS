//! Latency instrumentation: how long the kernel keeps interrupts disabled, and
//! how long an input event waits before the desktop handles it.
//!
//! Interrupts are off while a spin lock is held and for the whole of a system
//! call or interrupt handler (the CPU enters those through interrupt gates).
//! Every such section is timed with the TSC and folded into a maximum, a
//! histogram and the name of the worst offender, so a regression that makes the
//! machine unresponsive shows up as a number. Recording is a few atomic
//! operations; nothing here allocates or takes a lock.

use alloc::format;
use alloc::string::String;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// TSC cycles per microsecond once calibrated; zero disables measurement.
static CYCLES_PER_US: AtomicU64 = AtomicU64::new(0);
static READY: AtomicBool = AtomicBool::new(false);

/// What kind of section a measurement covers.
#[derive(Clone, Copy)]
pub enum Section {
    Syscall,
    Irq,
    Lock(&'static str),
}

static MAX_CYCLES: AtomicU64 = AtomicU64::new(0);
static MAX_SYSCALL: AtomicU64 = AtomicU64::new(0);
/// Slowest duration of each system call number, in microseconds. The maximum
/// alone says how long interrupts were masked, not which call spent it.
static SYSCALL_US: [AtomicU64; 80] = [const { AtomicU64::new(0) }; 80];
/// The caller and the length argument of the call that set [`SYSCALL_US`], and
/// how many calls of that number took longer than [`SLOW_US`].
static SYSCALL_PID: [AtomicU32; 80] = [const { AtomicU32::new(0) }; 80];
static SYSCALL_ARG: [AtomicU64; 80] = [const { AtomicU64::new(0) }; 80];
static SYSCALL_SLOW: [AtomicU32; 80] = [const { AtomicU32::new(0) }; 80];
static SLOW_TOTAL: AtomicU64 = AtomicU64::new(0);

/// Duration at which a call is counted as slow. A single long call is a
/// latency bug; a thousand medium ones starve the desktop just as badly.
const SLOW_US: u64 = 250;
static MAX_IRQ: AtomicU64 = AtomicU64::new(0);
static MAX_LOCK: AtomicU64 = AtomicU64::new(0);
static MAX_LOCK_NAME: AtomicPtr<u8> = AtomicPtr::new(core::ptr::null_mut());
static MAX_LOCK_NAME_LEN: AtomicUsize = AtomicUsize::new(0);
/// Sections shorter than 10 us, 100 us, 1 ms, 10 ms, 100 ms, and longer.
static BUCKETS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
static SECTIONS: AtomicU64 = AtomicU64::new(0);

/// Composed desktop frames, bucketed by duration. A maximum alone hides the
/// difference between a steady 16 ms and mostly 4 ms with a few stalls, which
/// is what a user actually feels.
const FRAME_BUCKET_US: u64 = 250;
static FRAMES: [AtomicU64; 80] = [const { AtomicU64::new(0) }; 80];
static FRAME_COUNT: AtomicU64 = AtomicU64::new(0);
/// Frames during which the desktop was switched away from. Their wall-clock
/// duration is another task's CPU time, so they are counted but not sampled.
static FRAMES_PREEMPTED: AtomicU64 = AtomicU64::new(0);
static FRAME_SUM_US: AtomicU64 = AtomicU64::new(0);
static FRAME_MAX_US: AtomicU64 = AtomicU64::new(0);

static INPUT_EVENTS: AtomicU64 = AtomicU64::new(0);
static INPUT_TOTAL_US: AtomicU64 = AtomicU64::new(0);
static INPUT_MAX_US: AtomicU64 = AtomicU64::new(0);

/// Starts measuring once the TSC rate is known.
pub fn enable(cycles_per_us: u64) {
    if cycles_per_us > 0 {
        CYCLES_PER_US.store(cycles_per_us, Ordering::Relaxed);
        READY.store(true, Ordering::Release);
    }
}

/// A timestamp, or zero before measurement is enabled.
#[inline]
pub fn now() -> u64 {
    if READY.load(Ordering::Relaxed) {
        // SAFETY: RDTSC has no memory effects; READY implies a usable TSC.
        unsafe { core::arch::x86_64::_rdtsc() }
    } else {
        0
    }
}

fn cycles_to_us(cycles: u64) -> u64 {
    cycles / CYCLES_PER_US.load(Ordering::Relaxed).max(1)
}

/// Records a section that began at `started` (a value from [`now`]).
pub fn note(section: Section, started: u64) {
    note_span(section, started, now());
}

/// Records a section that ended at `ended`. A system call that switches away
/// must measure only the time it actually ran: the wait afterwards is another
/// task's turn on the CPU, not time spent with interrupts masked.
fn note_span(section: Section, started: u64, ended: u64) {
    if started == 0 || ended < started {
        return;
    }
    let cycles = ended.wrapping_sub(started);
    SECTIONS.fetch_add(1, Ordering::Relaxed);
    let us = cycles_to_us(cycles);
    let bucket = match us {
        0..10 => 0,
        10..100 => 1,
        100..1_000 => 2,
        1_000..10_000 => 3,
        10_000..100_000 => 4,
        _ => 5,
    };
    BUCKETS[bucket].fetch_add(1, Ordering::Relaxed);
    if cycles > MAX_CYCLES.load(Ordering::Relaxed) {
        MAX_CYCLES.fetch_max(cycles, Ordering::Relaxed);
    }
    match section {
        Section::Syscall => {
            MAX_SYSCALL.fetch_max(cycles, Ordering::Relaxed);
        }
        Section::Irq => {
            MAX_IRQ.fetch_max(cycles, Ordering::Relaxed);
        }
        Section::Lock(name) => {
            if cycles > MAX_LOCK.fetch_max(cycles, Ordering::Relaxed) {
                // Racy by design: the name of one recent maximum is enough.
                MAX_LOCK_NAME_LEN.store(name.len(), Ordering::Relaxed);
                MAX_LOCK_NAME.store(name.as_ptr().cast_mut(), Ordering::Relaxed);
            }
        }
    }
}

/// Records a system call that began at `started`, attributing it to `number`,
/// the calling process and its length argument. The number is captured before
/// the call, which overwrites the return register.
pub fn note_syscall(number: u64, started: u64, ended: u64, pid: u64, argument: u64) {
    if started == 0 || ended < started {
        return;
    }
    let us = cycles_to_us(ended.wrapping_sub(started));
    if let Some(slot) = SYSCALL_US.get(number as usize) {
        if slot.fetch_max(us, Ordering::Relaxed) < us {
            // Racy by design: the identity of one recent maximum is enough.
            SYSCALL_PID[number as usize].store(pid as u32, Ordering::Relaxed);
            SYSCALL_ARG[number as usize].store(argument, Ordering::Relaxed);
        }
        if us >= SLOW_US {
            SYSCALL_SLOW[number as usize].fetch_add(1, Ordering::Relaxed);
            SLOW_TOTAL.fetch_add(1, Ordering::Relaxed);
        }
    }
    note_span(Section::Syscall, started, ended);
}

/// Records one composed desktop frame: everything from taking the damage list
/// to the pixels being in the framebuffer.
pub fn note_frame(us: u64, preempted: bool) {
    if preempted {
        FRAMES_PREEMPTED.fetch_add(1, Ordering::Relaxed);
        return;
    }
    FRAME_COUNT.fetch_add(1, Ordering::Relaxed);
    FRAME_SUM_US.fetch_add(us, Ordering::Relaxed);
    FRAME_MAX_US.fetch_max(us, Ordering::Relaxed);
    let index = (us / FRAME_BUCKET_US).min(FRAMES.len() as u64 - 1) as usize;
    if let Some(slot) = FRAMES.get(index) {
        slot.fetch_add(1, Ordering::Relaxed);
    }
}

/// Upper bound of the bucket holding the `percent`th frame, in microseconds.
fn frame_percentile(percent: u64) -> u64 {
    let total = FRAME_COUNT.load(Ordering::Relaxed);
    if total == 0 {
        return 0;
    }
    let want = total.saturating_mul(percent).div_ceil(100);
    let mut seen = 0u64;
    for (index, slot) in FRAMES.iter().enumerate() {
        seen += slot.load(Ordering::Relaxed);
        if seen >= want {
            return (index as u64 + 1) * FRAME_BUCKET_US;
        }
    }
    FRAME_MAX_US.load(Ordering::Relaxed)
}

/// Records how long an input event waited between the interrupt that produced
/// it and the desktop picking it up.
pub fn note_input(queued_at: u64) {
    if queued_at == 0 {
        return;
    }
    let us = cycles_to_us(now().wrapping_sub(queued_at));
    INPUT_EVENTS.fetch_add(1, Ordering::Relaxed);
    INPUT_TOTAL_US.fetch_add(us, Ordering::Relaxed);
    INPUT_MAX_US.fetch_max(us, Ordering::Relaxed);
}

/// Clears the maxima and histogram so a test can measure one interval.
pub fn reset() {
    for counter in [&MAX_CYCLES, &MAX_SYSCALL, &MAX_IRQ, &MAX_LOCK, &SECTIONS, &INPUT_EVENTS, &INPUT_TOTAL_US, &INPUT_MAX_US] {
        counter.store(0, Ordering::Relaxed);
    }
    for bucket in &BUCKETS {
        bucket.store(0, Ordering::Relaxed);
    }
    for slot in &SYSCALL_US {
        slot.store(0, Ordering::Relaxed);
    }
    for index in 0..SYSCALL_US.len() {
        SYSCALL_PID[index].store(0, Ordering::Relaxed);
        SYSCALL_ARG[index].store(0, Ordering::Relaxed);
        SYSCALL_SLOW[index].store(0, Ordering::Relaxed);
    }
    SLOW_TOTAL.store(0, Ordering::Relaxed);
    for slot in &FRAMES {
        slot.store(0, Ordering::Relaxed);
    }
    for counter in [&FRAME_COUNT, &FRAME_SUM_US, &FRAME_MAX_US, &FRAMES_PREEMPTED] {
        counter.store(0, Ordering::Relaxed);
    }
}

/// Text for `/sys/latency`.
pub fn report() -> String {
    if !READY.load(Ordering::Relaxed) {
        return String::from("unavailable: TSC not calibrated\n");
    }
    let lock_name = {
        let ptr = MAX_LOCK_NAME.load(Ordering::Relaxed);
        let len = MAX_LOCK_NAME_LEN.load(Ordering::Relaxed);
        if ptr.is_null() {
            "none"
        } else {
            // SAFETY: the pointer and length come from a `&'static str` stored by `note`.
            core::str::from_utf8(unsafe { core::slice::from_raw_parts(ptr, len) }).unwrap_or("?")
        }
    };
    let events = INPUT_EVENTS.load(Ordering::Relaxed);
    // The four slowest system calls by number, found without allocating, and
    // the four that most often ran long: a call that never sets a maximum can
    // still be what makes the desktop stutter.
    let mut slowest = [(0u64, 0u64, 0u64, 0u64); 4];
    let mut busiest = [(0u64, 0u64); 4];
    let top = slowest.len();
    for (number, slot) in SYSCALL_US.iter().enumerate() {
        let us = slot.load(Ordering::Relaxed);
        if us != 0 {
            let entry =
                (number as u64, us, u64::from(SYSCALL_PID[number].load(Ordering::Relaxed)), SYSCALL_ARG[number].load(Ordering::Relaxed));
            let mut at = 0;
            while at < top && slowest[at].1 >= us {
                at += 1;
            }
            if at < top {
                slowest.copy_within(at..top - 1, at + 1);
                slowest[at] = entry;
            }
        }
        let calls = u64::from(SYSCALL_SLOW[number].load(Ordering::Relaxed));
        if calls != 0 {
            let mut at = 0;
            while at < top && busiest[at].1 >= calls {
                at += 1;
            }
            if at < top {
                busiest.copy_within(at..top - 1, at + 1);
                busiest[at] = (number as u64, calls);
            }
        }
    }
    let mut slowest_text = String::new();
    for &(number, us, pid, argument) in &slowest {
        if us != 0 {
            let _ = write!(slowest_text, "{}{number}:{us}:pid{pid}:arg{argument}", if slowest_text.is_empty() { "" } else { "," });
        }
    }
    let mut busy_text = String::new();
    for &(number, calls) in &busiest {
        if calls != 0 {
            let _ = write!(busy_text, "{}{number}:{calls}", if busy_text.is_empty() { "" } else { "," });
        }
    }
    format!(
        "irq_off_max_us={}\nirq_off_syscall_max_us={}\nirq_off_interrupt_max_us={}\nirq_off_lock_max_us={} lock={lock_name}\n\
         irq_off_sections={}\nirq_off_under_10us={}\nirq_off_under_100us={}\nirq_off_under_1ms={}\nirq_off_under_10ms={}\nirq_off_under_100ms={}\nirq_off_over_100ms={}\n\
         input_events={events}\ninput_latency_mean_us={}\ninput_latency_max_us={}\nslowest_syscalls_us={slowest_text}\n\
         slow_syscalls_over_{SLOW_US}us_total={}\nslow_syscalls_over_{SLOW_US}us={busy_text}\n\
         frames={}\nframes_preempted={}\nframe_mean_us={}\nframe_p50_us={}\nframe_p95_us={}\nframe_p99_us={}\nframe_max_us={}\n",
        cycles_to_us(MAX_CYCLES.load(Ordering::Relaxed)),
        cycles_to_us(MAX_SYSCALL.load(Ordering::Relaxed)),
        cycles_to_us(MAX_IRQ.load(Ordering::Relaxed)),
        cycles_to_us(MAX_LOCK.load(Ordering::Relaxed)),
        SECTIONS.load(Ordering::Relaxed),
        BUCKETS[0].load(Ordering::Relaxed),
        BUCKETS[1].load(Ordering::Relaxed),
        BUCKETS[2].load(Ordering::Relaxed),
        BUCKETS[3].load(Ordering::Relaxed),
        BUCKETS[4].load(Ordering::Relaxed),
        BUCKETS[5].load(Ordering::Relaxed),
        INPUT_TOTAL_US.load(Ordering::Relaxed).checked_div(events).unwrap_or(0),
        INPUT_MAX_US.load(Ordering::Relaxed),
        SLOW_TOTAL.load(Ordering::Relaxed),
        FRAME_COUNT.load(Ordering::Relaxed),
        FRAMES_PREEMPTED.load(Ordering::Relaxed),
        FRAME_SUM_US.load(Ordering::Relaxed).checked_div(FRAME_COUNT.load(Ordering::Relaxed)).unwrap_or(0),
        frame_percentile(50),
        frame_percentile(95),
        frame_percentile(99),
        FRAME_MAX_US.load(Ordering::Relaxed),
    )
}
