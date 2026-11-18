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
/// Frame split: drawing into the back buffer versus copying it to the screen.
static FRAME_PAINT_SUM_US: AtomicU64 = AtomicU64::new(0);
static FRAME_PAINT_MAX_US: AtomicU64 = AtomicU64::new(0);
static FRAME_PRESENT_SUM_US: AtomicU64 = AtomicU64::new(0);
static FRAME_PRESENT_MAX_US: AtomicU64 = AtomicU64::new(0);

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
///
/// `paint_us` is the part spent drawing into the back buffer and `present_us`
/// the part spent copying damaged rows to video memory. A frame that is slow
/// because of the write-combined copy is a different problem from a slow
/// paint, and only the split tells them apart.
pub fn note_frame(us: u64, paint_us: u64, present_us: u64, preempted: bool) {
    PAINT_FRAMES.fetch_add(1, Ordering::Relaxed);
    if preempted {
        FRAMES_PREEMPTED.fetch_add(1, Ordering::Relaxed);
        return;
    }
    FRAME_PAINT_SUM_US.fetch_add(paint_us, Ordering::Relaxed);
    FRAME_PAINT_MAX_US.fetch_max(paint_us, Ordering::Relaxed);
    FRAME_PRESENT_SUM_US.fetch_add(present_us, Ordering::Relaxed);
    FRAME_PRESENT_MAX_US.fetch_max(present_us, Ordering::Relaxed);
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

/// Where a frame's paint time goes, in damage-rect order: the backdrop, the
/// windows (frames and glass), and the shell chrome. Cumulative microseconds,
/// reported per frame so the three shares are directly comparable.
pub const PAINT_STAGES: usize = 23;
/// Backdrop (wallpaper and desktop icons).
pub const PAINT_BACKDROP: usize = 0;
/// Window frames, shadows and glass, painted by the window manager.
pub const PAINT_WINDOWS: usize = 1;
/// Taskbar, launcher, toasts, switcher, menus and the cursor.
pub const PAINT_CHROME: usize = 2;
/// Anything else drawn by the desktop while repainting a damage rectangle.
pub const PAINT_OTHER: usize = 3;
/// The window stage split: elevation shadow, glass, client content, rim light.
pub const PAINT_WINDOW_SHADOW: usize = 4;
pub const PAINT_WINDOW_GLASS: usize = 5;
pub const PAINT_WINDOW_CONTENT: usize = 6;
pub const PAINT_WINDOW_LIGHT: usize = 7;
/// Building each window's occlusion from the windows above it.
pub const PAINT_WM_OCCLUSION: usize = 8;
/// The rest of the window manager's paint: animated and dock-bound windows,
/// ghosts and the snap preview, which the four window stages do not cover.
pub const PAINT_WM_EXTRA: usize = 9;
/// The overlay split of [`PAINT_WM_EXTRA`]: a window still travelling to or
/// from the dock, the picture of a closing window, and the snap preview laid
/// over the desktop while a window is dragged to an edge.
pub const PAINT_WM_DOCK: usize = 10;
pub const PAINT_WM_GHOSTS: usize = 11;
pub const PAINT_WM_SNAP: usize = 12;
/// What the window loop spends outside `Window::paint`: walking the stack and
/// allocating a body. Together with the next stage it makes the `windows`
/// total add up exactly instead of leaving a residue called "other".
pub const PAINT_WM_SCAN: usize = 13;
/// The inside of `Window::paint` that the four window stages do not describe:
/// the at-rest decision, the visible-piece subtraction and the `Subject` setup.
pub const PAINT_WM_SETUP: usize = 14;
/// The shell chrome split: the top panel, the dock's elevation shadow, its
/// glass, its gloss and buttons, and its rim light. They share one total today,
/// so a frame can say the shell costs 17 ms without saying which part of it is
/// the material and which is three icons.
pub const PAINT_CHROME_PANEL: usize = 15;
pub const PAINT_CHROME_DOCK_SHADOW: usize = 16;
pub const PAINT_CHROME_DOCK_GLASS: usize = 17;
pub const PAINT_CHROME_DOCK_ITEMS: usize = 18;
pub const PAINT_CHROME_DOCK_LIGHT: usize = 19;
/// The launcher, notifications, the window switcher and open menus.
pub const PAINT_CHROME_OVERLAYS: usize = 20;
/// The compositor's own drag feedback and a tooltip: small shapes over the scene.
pub const PAINT_CHROME_DRAG: usize = 21;
/// Copying the pointer sprite into the frame.
pub const PAINT_CHROME_CURSOR: usize = 22;
static PAINT_US: [AtomicU64; PAINT_STAGES] = [const { AtomicU64::new(0) }; PAINT_STAGES];

/// The kinds of overlay a paint can draw outside the four window stages.
pub const WM_EXTRA_DOCK: usize = 0;
pub const WM_EXTRA_GHOST: usize = 1;
pub const WM_EXTRA_SNAP: usize = 2;
const WM_EXTRA_KINDS: usize = 3;
/// Calls and visible pixels of each overlay, so a cost can be attributed to a
/// call and to a pixel as well as to a second.
static WM_EXTRA_CALLS: [AtomicU64; WM_EXTRA_KINDS] = [const { AtomicU64::new(0) }; WM_EXTRA_KINDS];
static WM_EXTRA_PX: [AtomicU64; WM_EXTRA_KINDS] = [const { AtomicU64::new(0) }; WM_EXTRA_KINDS];
/// Paint calls, which is one per damage rectangle per frame: the divisor that
/// says whether a frame's work was one big repaint or several overlapping ones.
static PAINT_RECTS: AtomicU64 = AtomicU64::new(0);
/// A frame's damage: how many rectangles, the pixels they cover, and the pixels
/// their bounding box covers. The gap between the last two is what a single
/// pass over the box would repaint for nothing.
static DAMAGE_RECTS: AtomicU64 = AtomicU64::new(0);
static DAMAGE_PX: AtomicU64 = AtomicU64::new(0);
static DAMAGE_BOUND_PX: AtomicU64 = AtomicU64::new(0);
static DAMAGE_FRAMES: AtomicU64 = AtomicU64::new(0);
/// Frames that painted at least one damage rectangle, preempted or not: the
/// divisor for the paint means. `FRAME_COUNT` deliberately excludes preempted
/// frames, but their paint work still happened.
static PAINT_FRAMES: AtomicU64 = AtomicU64::new(0);

/// Adds one paint stage's duration for one damage rectangle.
pub fn note_paint(stage: usize, us: u64) {
    if let Some(slot) = PAINT_US.get(stage) {
        slot.fetch_add(us, Ordering::Relaxed);
    }
}

/// Records one paint call: `Desktop::paint` runs the window manager once per
/// damage rectangle, so a frame with three rectangles paints the scene three
/// times, each clipped to one.
pub fn note_paint_rect() {
    PAINT_RECTS.fetch_add(1, Ordering::Relaxed);
}

/// Records one overlay draw of `kind` and how many of its pixels the clip left
/// visible.
pub fn note_wm_extra(kind: usize, pixels: u64) {
    if let (Some(calls), Some(px)) = (WM_EXTRA_CALLS.get(kind), WM_EXTRA_PX.get(kind)) {
        calls.fetch_add(1, Ordering::Relaxed);
        px.fetch_add(pixels, Ordering::Relaxed);
    }
}

/// (calls, visible pixels) of each overlay kind since the last [`reset_paint`].
pub fn wm_extra_counts() -> [(u64, u64); WM_EXTRA_KINDS] {
    let mut out = [(0, 0); WM_EXTRA_KINDS];
    for (slot, (calls, px)) in out.iter_mut().zip(WM_EXTRA_CALLS.iter().zip(WM_EXTRA_PX.iter())) {
        *slot = (calls.load(Ordering::Relaxed), px.load(Ordering::Relaxed));
    }
    out
}

/// One stage's microseconds since the last [`reset_paint`].
pub fn paint_stage(stage: usize) -> u64 {
    PAINT_US.get(stage).map_or(0, |slot| slot.load(Ordering::Relaxed))
}

/// One stage's microseconds per painted frame since the last reset: the same
/// divisor the other stage means use, so the shares add up.
pub fn paint_share(stage: usize) -> u64 {
    paint_stage(stage) / PAINT_FRAMES.load(Ordering::Relaxed).max(1)
}

/// Paint calls per frame since the last [`reset_paint`]: one per damage
/// rectangle, so this says whether a frame was painted in one piece or several.
pub fn paint_rects() -> u64 {
    PAINT_RECTS.load(Ordering::Relaxed) / PAINT_FRAMES.load(Ordering::Relaxed).max(1)
}

/// Records one frame's damage as the rectangles it is made of, the pixels they
/// cover and the pixels their bounding box covers.
pub fn note_damage(rects: u64, px: u64, bound_px: u64) {
    DAMAGE_FRAMES.fetch_add(1, Ordering::Relaxed);
    DAMAGE_RECTS.fetch_add(rects, Ordering::Relaxed);
    DAMAGE_PX.fetch_add(px, Ordering::Relaxed);
    DAMAGE_BOUND_PX.fetch_add(bound_px, Ordering::Relaxed);
}

/// Per-frame means of (rectangles, damaged pixels, bounding-box pixels).
pub fn damage_means() -> (u64, u64, u64) {
    let frames = DAMAGE_FRAMES.load(Ordering::Relaxed).max(1);
    (
        DAMAGE_RECTS.load(Ordering::Relaxed) / frames,
        DAMAGE_PX.load(Ordering::Relaxed) / frames,
        DAMAGE_BOUND_PX.load(Ordering::Relaxed) / frames,
    )
}

/// The four window stages' accumulated microseconds, not a mean: the window
/// manager subtracts a snapshot of this from the time its loop took to see how
/// much of `Window::paint` the stages did not describe.
pub fn window_stage_us() -> u64 {
    [PAINT_WINDOW_SHADOW, PAINT_WINDOW_GLASS, PAINT_WINDOW_CONTENT, PAINT_WINDOW_LIGHT]
        .iter()
        .map(|&stage| PAINT_US[stage].load(Ordering::Relaxed))
        .sum()
}

/// Glass bodies reused from a window's cache instead of being re-rendered,
/// and the pixels that saved.
static GLASS_REUSES: AtomicU64 = AtomicU64::new(0);
static GLASS_REUSED_PX: AtomicU64 = AtomicU64::new(0);

/// Windows painted through the scaled/faded animation path and through the
/// maximised path, whose costs the four window stages do not describe.
static WINDOWS_ANIMATED: AtomicU64 = AtomicU64::new(0);
static WINDOWS_MAXIMIZED: AtomicU64 = AtomicU64::new(0);

/// Drag responsiveness, as two separate hops. A fast frame that starts late
/// still feels slow, so the wait for the pointer to move the window and the
/// wait for those pixels to reach the screen are measured apart.
///
/// * *to geometry*: the pointer interrupt queued an event, and the grabbed
///   window's frame changed because of it.
/// * *to present*: that frame change was painted and copied to the screen.
///
/// Both are bucketed at [`DRAG_BUCKET_US`] so a median and a p95 can be
/// reported without keeping every sample.
const DRAG_BUCKET_US: u64 = 500;
const DRAG_BUCKETS: usize = 300;
static DRAG_TO_GEOMETRY: [AtomicU64; DRAG_BUCKETS] = [const { AtomicU64::new(0) }; DRAG_BUCKETS];
static DRAG_TO_PRESENT: [AtomicU64; DRAG_BUCKETS] = [const { AtomicU64::new(0) }; DRAG_BUCKETS];
static DRAG_GEOMETRY_COUNT: AtomicU64 = AtomicU64::new(0);
static DRAG_PRESENT_COUNT: AtomicU64 = AtomicU64::new(0);
static DRAG_GEOMETRY_MAX_US: AtomicU64 = AtomicU64::new(0);
static DRAG_PRESENT_MAX_US: AtomicU64 = AtomicU64::new(0);
/// Pointer events taken from the queue, and of those the ones that moved a
/// grabbed window: the difference is motion the compositor never had to honour.
static POINTER_EVENTS: AtomicU64 = AtomicU64::new(0);
static DRAG_MOVES: AtomicU64 = AtomicU64::new(0);
/// When the pointer event now being handled was queued (TSC, 0 if unknown).
static POINTER_QUEUED_AT: AtomicU64 = AtomicU64::new(0);
/// When the last unpresented grabbed move changed the frame.
static DRAG_GEOMETRY_AT: AtomicU64 = AtomicU64::new(0);

fn record(buckets: &[AtomicU64], count: &AtomicU64, max: &AtomicU64, us: u64) {
    count.fetch_add(1, Ordering::Relaxed);
    if us > max.load(Ordering::Relaxed) {
        max.fetch_max(us, Ordering::Relaxed);
    }
    let index = (us / DRAG_BUCKET_US).min(buckets.len() as u64 - 1) as usize;
    if let Some(slot) = buckets.get(index) {
        slot.fetch_add(1, Ordering::Relaxed);
    }
}

/// Upper bound of the bucket holding the `percent`th sample, in microseconds.
fn percentile(buckets: &[AtomicU64], count: &AtomicU64, max: &AtomicU64, percent: u64) -> u64 {
    let total = count.load(Ordering::Relaxed);
    if total == 0 {
        return 0;
    }
    let want = total.saturating_mul(percent).div_ceil(100);
    let mut seen = 0u64;
    for (index, slot) in buckets.iter().enumerate() {
        seen += slot.load(Ordering::Relaxed);
        if seen >= want {
            // The **lower** edge of the bucket holding the sample. A bucket's
            // upper edge can be above the largest sample actually recorded, so
            // quoting it let a reported p95 come out larger than the reported
            // maximum of the same set. A lower edge never can.
            return ((index as u64) * DRAG_BUCKET_US).min(max.load(Ordering::Relaxed));
        }
    }
    max.load(Ordering::Relaxed)
}

/// One pointer event left the queue; `queued_at` is when the interrupt that
/// decoded it pushed it.
pub fn note_pointer(queued_at: u64) {
    POINTER_EVENTS.fetch_add(1, Ordering::Relaxed);
    POINTER_QUEUED_AT.store(queued_at, Ordering::Relaxed);
}

/// A grabbed window's frame changed because of the event just handled.
pub fn note_drag_geometry() {
    let at = now();
    if at == 0 {
        return;
    }
    DRAG_MOVES.fetch_add(1, Ordering::Relaxed);
    let queued = POINTER_QUEUED_AT.load(Ordering::Relaxed);
    if queued != 0 && at > queued {
        record(&DRAG_TO_GEOMETRY, &DRAG_GEOMETRY_COUNT, &DRAG_GEOMETRY_MAX_US, cycles_to_us(at - queued));
    }
    DRAG_GEOMETRY_AT.store(at, Ordering::Relaxed);
}

/// The frame carrying the last grabbed move is in the framebuffer.
pub fn note_drag_presented() {
    let geometry = DRAG_GEOMETRY_AT.swap(0, Ordering::Relaxed);
    if geometry == 0 {
        return;
    }
    let at = now();
    if at == 0 || at < geometry {
        return;
    }
    record(&DRAG_TO_PRESENT, &DRAG_PRESENT_COUNT, &DRAG_PRESENT_MAX_US, cycles_to_us(at - geometry));
}

/// Drag responsiveness for the second just measured.
#[derive(Clone, Copy, Debug, Default)]
pub struct DragLatency {
    /// Pointer events taken from the queue.
    pub pointer_events: u64,
    /// Of those, the ones that moved a grabbed window's frame.
    pub moves: u64,
    /// Frames presented that carried a move.
    pub presented: u64,
    /// (median, p95, worst) of pointer arrival to frame change, microseconds.
    pub to_geometry: (u64, u64, u64),
    /// (median, p95, worst) of frame change to pixels on screen, microseconds.
    pub to_present: (u64, u64, u64),
}

/// Drag responsiveness since the last [`reset_paint`].
pub fn drag_latency() -> DragLatency {
    let triple = |buckets: &[AtomicU64], count: &AtomicU64, max: &AtomicU64| {
        (percentile(buckets, count, max, 50), percentile(buckets, count, max, 95), max.load(Ordering::Relaxed))
    };
    DragLatency {
        pointer_events: POINTER_EVENTS.load(Ordering::Relaxed),
        moves: DRAG_MOVES.load(Ordering::Relaxed),
        presented: DRAG_PRESENT_COUNT.load(Ordering::Relaxed),
        to_geometry: triple(&DRAG_TO_GEOMETRY, &DRAG_GEOMETRY_COUNT, &DRAG_GEOMETRY_MAX_US),
        to_present: triple(&DRAG_TO_PRESENT, &DRAG_PRESENT_COUNT, &DRAG_PRESENT_MAX_US),
    }
}

pub fn note_window_animated() {
    WINDOWS_ANIMATED.fetch_add(1, Ordering::Relaxed);
}

pub fn note_window_maximized() {
    WINDOWS_MAXIMIZED.fetch_add(1, Ordering::Relaxed);
}

/// (animated, maximised) windows painted since the last [`reset_paint`].
pub fn window_paths() -> (u64, u64) {
    (WINDOWS_ANIMATED.load(Ordering::Relaxed), WINDOWS_MAXIMIZED.load(Ordering::Relaxed))
}

/// Glass bodies rendered into their cache, each a full material pass over the
/// window's body.
static GLASS_REBUILDS: AtomicU64 = AtomicU64::new(0);

/// Records one body rebuilt into its cache.
pub fn note_glass_rebuild() {
    GLASS_REBUILDS.fetch_add(1, Ordering::Relaxed);
}

/// Bodies rebuilt since boot.
pub fn glass_rebuilds() -> u64 {
    GLASS_REBUILDS.load(Ordering::Relaxed)
}

/// Records one damage piece drawn from a cached glass body.
pub fn note_glass_reuse(pixels: u64) {
    GLASS_REUSES.fetch_add(1, Ordering::Relaxed);
    GLASS_REUSED_PX.fetch_add(pixels, Ordering::Relaxed);
}

/// (pieces reused, pixels reused) since boot.
pub fn glass_reuse() -> (u64, u64) {
    (GLASS_REUSES.load(Ordering::Relaxed), GLASS_REUSED_PX.load(Ordering::Relaxed))
}

/// Starts a fresh paint window. The desktop calls this after reporting a
/// second's stages, so a stage mean describes the frames just measured instead
/// of every frame since boot: a since-boot mean is diluted by a thousand cheap
/// idle frames and cannot describe a drag.
pub fn reset_paint() {
    for slot in &PAINT_US {
        slot.store(0, Ordering::Relaxed);
    }
    for slot in WM_EXTRA_CALLS.iter().chain(WM_EXTRA_PX.iter()) {
        slot.store(0, Ordering::Relaxed);
    }
    PAINT_RECTS.store(0, Ordering::Relaxed);
    // The reuse counters keep counting from boot: their report says so.
    PAINT_FRAMES.store(0, Ordering::Relaxed);
    WINDOWS_ANIMATED.store(0, Ordering::Relaxed);
    WINDOWS_MAXIMIZED.store(0, Ordering::Relaxed);
    for slot in DRAG_TO_GEOMETRY.iter().chain(DRAG_TO_PRESENT.iter()) {
        slot.store(0, Ordering::Relaxed);
    }
    for slot in [&DRAG_GEOMETRY_COUNT, &DRAG_PRESENT_COUNT, &DRAG_GEOMETRY_MAX_US, &DRAG_PRESENT_MAX_US, &POINTER_EVENTS, &DRAG_MOVES] {
        slot.store(0, Ordering::Relaxed);
    }
    for slot in [&DAMAGE_RECTS, &DAMAGE_PX, &DAMAGE_BOUND_PX, &DAMAGE_FRAMES] {
        slot.store(0, Ordering::Relaxed);
    }
}

/// Per-frame means of the backdrop, window and chrome paint groups since the
/// last [`reset_paint`].
pub fn paint_means() -> (u64, u64, u64) {
    let frames = PAINT_FRAMES.load(Ordering::Relaxed).max(1);
    let mean = |stage: usize| PAINT_US[stage].load(Ordering::Relaxed) / frames;
    (mean(PAINT_BACKDROP), mean(PAINT_WINDOWS), mean(PAINT_CHROME))
}

/// Per-frame means of the window manager's occlusion work and of the draws
/// outside the four window stages.
pub fn wm_paint_means() -> (u64, u64) {
    let frames = PAINT_FRAMES.load(Ordering::Relaxed).max(1);
    let mean = |stage: usize| PAINT_US[stage].load(Ordering::Relaxed) / frames;
    (mean(PAINT_WM_OCCLUSION), mean(PAINT_WM_EXTRA))
}

/// Per-frame means of the overlay split, the loop outside `Window::paint`, and
/// the part of `Window::paint` the four stages do not describe. With these the
/// `windows` total is the exact sum of its parts.
pub fn wm_split_means() -> (u64, u64, u64, u64, u64) {
    let frames = PAINT_FRAMES.load(Ordering::Relaxed).max(1);
    let mean = |stage: usize| PAINT_US[stage].load(Ordering::Relaxed) / frames;
    (mean(PAINT_WM_DOCK), mean(PAINT_WM_GHOSTS), mean(PAINT_WM_SNAP), mean(PAINT_WM_SCAN), mean(PAINT_WM_SETUP))
}

/// Per-frame means of the window stage: shadow, glass, content and light.
pub fn window_paint_means() -> (u64, u64, u64, u64) {
    let frames = PAINT_FRAMES.load(Ordering::Relaxed).max(1);
    let mean = |stage: usize| PAINT_US[stage].load(Ordering::Relaxed) / frames;
    (mean(PAINT_WINDOW_SHADOW), mean(PAINT_WINDOW_GLASS), mean(PAINT_WINDOW_CONTENT), mean(PAINT_WINDOW_LIGHT))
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
    for slot in &PAINT_US {
        slot.store(0, Ordering::Relaxed);
    }
    GLASS_REUSES.store(0, Ordering::Relaxed);
    GLASS_REUSED_PX.store(0, Ordering::Relaxed);
    PAINT_FRAMES.store(0, Ordering::Relaxed);
    for counter in [
        &FRAME_COUNT,
        &FRAME_SUM_US,
        &FRAME_MAX_US,
        &FRAME_PAINT_SUM_US,
        &FRAME_PAINT_MAX_US,
        &FRAME_PRESENT_SUM_US,
        &FRAME_PRESENT_MAX_US,
        &FRAMES_PREEMPTED,
    ] {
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
         frames={}\nframes_preempted={}\nframe_mean_us={}\nframe_p50_us={}\nframe_p95_us={}\nframe_p99_us={}\nframe_max_us={}\n\
         frame_paint_mean_us={}\nframe_paint_max_us={}\nframe_present_mean_us={}\nframe_present_max_us={}\n",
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
        FRAME_PAINT_SUM_US.load(Ordering::Relaxed).checked_div(FRAME_COUNT.load(Ordering::Relaxed)).unwrap_or(0),
        FRAME_PAINT_MAX_US.load(Ordering::Relaxed),
        FRAME_PRESENT_SUM_US.load(Ordering::Relaxed).checked_div(FRAME_COUNT.load(Ordering::Relaxed)).unwrap_or(0),
        FRAME_PRESENT_MAX_US.load(Ordering::Relaxed),
    ) + &format!(
        "paint_backdrop_mean_us={}\npaint_windows_mean_us={}\npaint_chrome_mean_us={}\npaint_other_mean_us={}\n",
        PAINT_US[PAINT_BACKDROP].load(Ordering::Relaxed).checked_div(PAINT_FRAMES.load(Ordering::Relaxed).max(1)).unwrap_or(0),
        PAINT_US[PAINT_WINDOWS].load(Ordering::Relaxed).checked_div(PAINT_FRAMES.load(Ordering::Relaxed).max(1)).unwrap_or(0),
        PAINT_US[PAINT_CHROME].load(Ordering::Relaxed).checked_div(PAINT_FRAMES.load(Ordering::Relaxed).max(1)).unwrap_or(0),
        PAINT_US[PAINT_OTHER].load(Ordering::Relaxed).checked_div(PAINT_FRAMES.load(Ordering::Relaxed).max(1)).unwrap_or(0),
    )
}
