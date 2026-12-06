//! Benchmark-only counters for the compositor (`--features bench`).
//!
//! Only images built by `cargo xtask bench` compile this module. Once a second
//! the desktop logs one `bench:` line describing that second: composed frames,
//! the frame-time distribution, the paint/present split, heap allocations made
//! inside `Desktop::paint_region`, recomposition regions, and how much of the
//! second the shell task spent running instead of halted. The same guest
//! configuration can therefore be measured before and after a change without a
//! host profiler, and the numbers come from the kernel's own clocks.

use alloc::format;
use alloc::string::String;
use core::sync::atomic::{AtomicU64, Ordering};

/// Frame-time histogram bucket width. The all-frame distribution runs well
/// past 80 ms when the guest is CPU-bound, so the bench histogram is coarser
/// and far taller than `/sys/latency`; an 80-bucket histogram used to cap every
/// p95 at 20 ms and hid the frames this benchmark exists to measure.
const BUCKET_US: u64 = 1_000;
const BUCKETS: usize = 512;

static FRAMES: AtomicU64 = AtomicU64::new(0);
static PREEMPTED: AtomicU64 = AtomicU64::new(0);
/// Sampled frames: those whose whole paint ran without a context switch.
static TOTAL_US: AtomicU64 = AtomicU64::new(0);
static MAX_US: AtomicU64 = AtomicU64::new(0);
/// Every presented frame, preempted or not. This is the end-to-end cost a user
/// waits for; the sampled figures above stay for continuity with older runs.
static ALL_TOTAL_US: AtomicU64 = AtomicU64::new(0);
static ALL_MAX_US: AtomicU64 = AtomicU64::new(0);
static PAINT_SUM_US: AtomicU64 = AtomicU64::new(0);
static PAINT_MAX_US: AtomicU64 = AtomicU64::new(0);
static PRESENT_SUM_US: AtomicU64 = AtomicU64::new(0);
static PRESENT_MAX_US: AtomicU64 = AtomicU64::new(0);
static BUCKETS_US: [AtomicU64; BUCKETS] = [const { AtomicU64::new(0) }; BUCKETS];
static ALL_BUCKETS_US: [AtomicU64; BUCKETS] = [const { AtomicU64::new(0) }; BUCKETS];
/// Successful heap allocations made between the brackets of `paint_region`.
static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
/// Recomposition regions painted, one per `Desktop::paint_region` call.
static REGIONS: AtomicU64 = AtomicU64::new(0);
/// TSC microseconds the desktop loop was running rather than halted.
static BUSY_US: AtomicU64 = AtomicU64::new(0);
/// Desktop-loop iterations, and where the pre-halt part went. These separate
/// real shell work from time the host stole while the guest was runnable.
static LOOPS: AtomicU64 = AtomicU64::new(0);
static LOG_US: AtomicU64 = AtomicU64::new(0);
static POLL_US: AtomicU64 = AtomicU64::new(0);
static HOUSE_US: AtomicU64 = AtomicU64::new(0);
static UPDATE_US: AtomicU64 = AtomicU64::new(0);
static NET_US: AtomicU64 = AtomicU64::new(0);
static WM_UPDATE_US: AtomicU64 = AtomicU64::new(0);
/// Damage composition of the sampled (non-preempted) frames, so the frame mean
/// can be read next to the population it was taken from instead of as a bare
/// number.
static SAMPLED_DAMAGE_FRAMES: AtomicU64 = AtomicU64::new(0);
static SAMPLED_DAMAGE_PX: AtomicU64 = AtomicU64::new(0);
static SAMPLED_DAMAGE_PX_MAX: AtomicU64 = AtomicU64::new(0);
/// Actual per-frame count, including preempted frames. The old report summed
/// frames from one-second samples whose *mean* damage crossed the threshold,
/// which could describe a whole second as full-screen because of two moving
/// windows.
static ALL_FULL_SCREEN: AtomicU64 = AtomicU64::new(0);
static SAMPLED_FULL_SCREEN: AtomicU64 = AtomicU64::new(0);
static LAST_SAMPLE_MS: AtomicU64 = AtomicU64::new(0);

/// Records one composed frame. Preempted frames still count as frames, but
/// their wall-clock duration is another task's CPU time, so they are not
/// sampled in the distribution (the same rule `/sys/latency` uses).
pub fn note_frame(frame_us: u64, paint_us: u64, present_us: u64, preempted: bool) {
    FRAMES.fetch_add(1, Ordering::Relaxed);
    ALL_TOTAL_US.fetch_add(frame_us, Ordering::Relaxed);
    ALL_MAX_US.fetch_max(frame_us, Ordering::Relaxed);
    if let Some(slot) = ALL_BUCKETS_US.get((frame_us / BUCKET_US).min(BUCKETS as u64 - 1) as usize) {
        slot.fetch_add(1, Ordering::Relaxed);
    }
    if preempted {
        PREEMPTED.fetch_add(1, Ordering::Relaxed);
        return;
    }
    TOTAL_US.fetch_add(frame_us, Ordering::Relaxed);
    MAX_US.fetch_max(frame_us, Ordering::Relaxed);
    PAINT_SUM_US.fetch_add(paint_us, Ordering::Relaxed);
    PAINT_MAX_US.fetch_max(paint_us, Ordering::Relaxed);
    PRESENT_SUM_US.fetch_add(present_us, Ordering::Relaxed);
    PRESENT_MAX_US.fetch_max(present_us, Ordering::Relaxed);
    let index = (frame_us / BUCKET_US).min(BUCKETS as u64 - 1) as usize;
    if let Some(slot) = BUCKETS_US.get(index) {
        slot.fetch_add(1, Ordering::Relaxed);
    }
}

/// Records what one whole present path allocated and how many regions it
/// painted. The bracket covers damage collection, region planning and paint.
pub fn note_frame_paint(allocations: u64, regions: u64) {
    ALLOCATIONS.fetch_add(allocations, Ordering::Relaxed);
    REGIONS.fetch_add(regions, Ordering::Relaxed);
}

/// Records the damage of one composed frame. Only frames that were not
/// preempted enter the sampled population, matching the frame-time rule.
pub fn note_frame_damage(damage_px: u64, full_screen: bool, preempted: bool) {
    if full_screen {
        ALL_FULL_SCREEN.fetch_add(1, Ordering::Relaxed);
    }
    if preempted {
        return;
    }
    SAMPLED_DAMAGE_FRAMES.fetch_add(1, Ordering::Relaxed);
    SAMPLED_DAMAGE_PX.fetch_add(damage_px, Ordering::Relaxed);
    SAMPLED_DAMAGE_PX_MAX.fetch_max(damage_px, Ordering::Relaxed);
    if full_screen {
        SAMPLED_FULL_SCREEN.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn note_loop() {
    LOOPS.fetch_add(1, Ordering::Relaxed);
}

pub fn note_log(us: u64) {
    LOG_US.fetch_add(us, Ordering::Relaxed);
}

pub fn note_poll(us: u64) {
    POLL_US.fetch_add(us, Ordering::Relaxed);
}

pub fn note_housekeeping(us: u64) {
    HOUSE_US.fetch_add(us, Ordering::Relaxed);
}

pub fn note_update(us: u64) {
    UPDATE_US.fetch_add(us, Ordering::Relaxed);
}

pub fn note_net(us: u64) {
    NET_US.fetch_add(us, Ordering::Relaxed);
}

pub fn note_wm_update(us: u64) {
    WM_UPDATE_US.fetch_add(us, Ordering::Relaxed);
}

/// Adds the span of one desktop-loop iteration that ran without halting.
pub fn note_cpu(started_tsc: u64) {
    if started_tsc == 0 {
        return;
    }
    let ended = crate::time::tsc_now();
    if ended <= started_tsc {
        return;
    }
    let per_us = crate::time::tsc_per_us().max(1);
    BUSY_US.fetch_add(ended.saturating_sub(started_tsc) / per_us, Ordering::Relaxed);
}

fn percentile(buckets: &[AtomicU64; BUCKETS], percent: u64, max_us: u64) -> u64 {
    let total: u64 = buckets.iter().map(|slot| slot.load(Ordering::Relaxed)).sum();
    if total == 0 {
        return 0;
    }
    let want = total.saturating_mul(percent).div_ceil(100);
    let mut seen = 0u64;
    for (index, slot) in buckets.iter().enumerate() {
        seen += slot.load(Ordering::Relaxed);
        if seen >= want {
            return ((index as u64 + 1) * BUCKET_US).min(max_us);
        }
    }
    max_us
}

/// Logs the previous second's numbers once a second has elapsed.
pub fn sample(now_ms: u64) {
    let last = LAST_SAMPLE_MS.load(Ordering::Relaxed);
    if last == 0 {
        LAST_SAMPLE_MS.store(now_ms.max(1), Ordering::Relaxed);
        return;
    }
    let elapsed_ms = now_ms.saturating_sub(last);
    if elapsed_ms < 1_000 {
        return;
    }
    LAST_SAMPLE_MS.store(now_ms, Ordering::Relaxed);
    // Percentiles read the buckets and the maximum, so they are taken before
    // any of those counters are reset.
    let max_before = MAX_US.load(Ordering::Relaxed);
    let all_max_before = ALL_MAX_US.load(Ordering::Relaxed);
    let p50 = percentile(&BUCKETS_US, 50, max_before);
    let p95 = percentile(&BUCKETS_US, 95, max_before);
    let p99 = percentile(&BUCKETS_US, 99, max_before);
    let all_p95 = percentile(&ALL_BUCKETS_US, 95, all_max_before);
    let all_p99 = percentile(&ALL_BUCKETS_US, 99, all_max_before);
    let frames = FRAMES.swap(0, Ordering::Relaxed);
    let preempted = PREEMPTED.swap(0, Ordering::Relaxed);
    let total_us = TOTAL_US.swap(0, Ordering::Relaxed);
    let max_us = MAX_US.swap(0, Ordering::Relaxed);
    let all_total_us = ALL_TOTAL_US.swap(0, Ordering::Relaxed);
    let all_max_us = ALL_MAX_US.swap(0, Ordering::Relaxed);
    let paint_sum = PAINT_SUM_US.swap(0, Ordering::Relaxed);
    let paint_max = PAINT_MAX_US.swap(0, Ordering::Relaxed);
    let present_sum = PRESENT_SUM_US.swap(0, Ordering::Relaxed);
    let present_max = PRESENT_MAX_US.swap(0, Ordering::Relaxed);
    for slot in &BUCKETS_US {
        slot.store(0, Ordering::Relaxed);
    }
    for slot in &ALL_BUCKETS_US {
        slot.store(0, Ordering::Relaxed);
    }
    let allocations = ALLOCATIONS.swap(0, Ordering::Relaxed);
    let regions = REGIONS.swap(0, Ordering::Relaxed);
    let busy_us = BUSY_US.swap(0, Ordering::Relaxed);
    let loops = LOOPS.swap(0, Ordering::Relaxed);
    let log_us = LOG_US.swap(0, Ordering::Relaxed);
    let poll_us = POLL_US.swap(0, Ordering::Relaxed);
    let house_us = HOUSE_US.swap(0, Ordering::Relaxed);
    let update_us = UPDATE_US.swap(0, Ordering::Relaxed);
    let net_us = NET_US.swap(0, Ordering::Relaxed);
    let wm_update_us = WM_UPDATE_US.swap(0, Ordering::Relaxed);
    let sampled_damage_frames = SAMPLED_DAMAGE_FRAMES.swap(0, Ordering::Relaxed);
    let sampled_damage_px = SAMPLED_DAMAGE_PX.swap(0, Ordering::Relaxed);
    let sampled_damage_max = SAMPLED_DAMAGE_PX_MAX.swap(0, Ordering::Relaxed);
    let all_full_screen = ALL_FULL_SCREEN.swap(0, Ordering::Relaxed);
    let sampled_full_screen = SAMPLED_FULL_SCREEN.swap(0, Ordering::Relaxed);
    let (backdrop_us, windows_us, chrome_us) = crate::latency::paint_means();
    let (_, glass_us, _, _) = crate::latency::window_paint_means();
    let (damage_rects, damage_px, _) = crate::latency::damage_means();
    // Means are over sampled (non-preempted) frames; preempted frames had no
    // meaningful paint time of their own.
    let sampled = frames.saturating_sub(preempted).max(1);
    let frame_divisor = frames.max(1);
    let text: String = format!(
        "bench frames={frames} sampled={sampled} preempted={preempted} total_us={total_us} mean_us={} p50_us={p50} p95_us={p95} p99_us={p99} \
         max_us={max_us} total_all_us={all_total_us} mean_all_us={} p95_all_us={all_p95} p99_all_us={all_p99} max_all_us={all_max_us} \
         paint_mean_us={} paint_max_us={paint_max} present_mean_us={} present_max_us={present_max} \
         allocs={allocations} regions={regions} busy_us={busy_us} wall_us={} loops={loops} log_us={log_us} poll_us={poll_us} house_us={house_us} net_us={net_us} update_us={update_us} wm_update_us={wm_update_us} backdrop_us={backdrop_us} \
         windows_us={windows_us} glass_us={glass_us} chrome_us={chrome_us} damage_rects={damage_rects} damage_px={damage_px} \
         full_screen_frames={all_full_screen} sampled_damage_mean_px={} sampled_damage_max_px={sampled_damage_max} sampled_full_screen_frames={sampled_full_screen}",
        total_us / sampled,
        all_total_us / frame_divisor,
        paint_sum / sampled,
        present_sum / sampled,
        elapsed_ms.saturating_mul(1_000),
        sampled_damage_px / sampled_damage_frames.max(1),
    );
    crate::log::info!("desktop", "{text}");
}
