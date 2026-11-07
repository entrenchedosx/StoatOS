//! Hostile-client regression test for shared-memory window surfaces.
//!
//! Drives the raw ABI the way a malicious or buggy client would: invalid and
//! foreign handles, malformed structures and pointers, presents of the wrong
//! buffer, mixed copy and shared presents, pointers into a mapped surface,
//! quota exhaustion, rapid create/map/destroy cycles, and child processes that
//! execute from a surface, touch one after destroying its window, or crash while
//! holding one. After every hostile step the kernel's frame counts must return
//! to where they started.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use core::mem::size_of;
use tiger_rt::protocol::{
    ARGB8888, CreateSpec, PRESENT_FULL_REDRAW, PresentSpec, SURFACE_INFO_BYTES, SURFACE_PRESENT_BYTES, SURFACE_STALE, SurfaceInfo,
    SurfacePresent,
};
use tiger_rt::{self as rt, number as n};

rt::entry!(main);

const MODE_FILE: &str = "/tmp/surface-probe-mode";
const CHILD: &str = "/bin/surface-probe-child.elf";

fn fail(message: &str) -> ! {
    rt::print(&format!("surface-probe FAILED: {message}\n"));
    rt::exit(1)
}

fn check(ok: bool, message: &str) {
    if !ok {
        fail(message);
    }
}

fn raw(number: usize, a: usize, b: usize, c: usize, d: usize) -> i64 {
    // SAFETY: this isolated test deliberately passes invalid arguments to the
    // kernel's validation; Rust never dereferences them itself.
    unsafe { rt::syscall(number, a, b, c, d) }
}

fn read_sys(path: &str) -> String {
    let mut buffer = [0u8; 4096];
    match rt::read_file(path, &mut buffer) {
        Ok(length) => String::from_utf8_lossy(&buffer[..length]).into_owned(),
        Err(_) => String::new(),
    }
}

fn field(report: &str, key: &str) -> u64 {
    report
        .lines()
        .find_map(|line| line.split_whitespace().find_map(|word| word.strip_prefix(key)?.strip_prefix('=')?.parse().ok()))
        .unwrap_or(0)
}

fn shared_runs() -> u64 {
    field(&read_sys("/sys/gui"), "shared_runs")
}

/// Frames held by shared surfaces, in KiB: zero when none exist.
fn shared_kib() -> u64 {
    field(&read_sys("/sys/gui"), "shared_kib")
}

/// No surface exists beyond the starting ones. Both numbers are the kernel's own
/// count of shared runs and of frames held by them (a frame is counted until it
/// has been returned to the allocator), so a surface leaked by any step below
/// shows up exactly; free-frame totals are not used because the kernel heap
/// legitimately grows while windows are created.
fn clean(runs_before: u64, kib_before: u64) -> bool {
    shared_runs() == runs_before && shared_kib() == kib_before
}

fn create(width: u32, height: u32, title: &str) -> usize {
    let spec = CreateSpec::new(width, height, 5, title).unwrap_or_else(|_| fail("build window spec"));
    match rt::window_create(&spec) {
        Ok(handle) => handle,
        Err(error) => fail(&format!("create window {width}x{height}: {}", error.0)),
    }
}

fn map_raw(handle: usize, out: usize, len: usize) -> i64 {
    raw(n::SURFACE_MAP, handle, out, len, 0)
}

fn present_raw(handle: usize, request: &SurfacePresent) -> i64 {
    raw(n::SURFACE_PRESENT, handle, request as *const _ as usize, SURFACE_PRESENT_BYTES, 0)
}

/// A window's two buffers as pixel slices.
fn buffers<'a>(info: &SurfaceInfo) -> [&'a mut [u32]; 2] {
    let pixels = info.stride as usize * info.height as usize;
    let at = |index: u64| {
        // SAFETY: the kernel mapped both buffers read/write at these addresses
        // for the life of the window; the test is the only user of them.
        unsafe { core::slice::from_raw_parts_mut((info.addr + index * u64::from(info.buffer_bytes)) as *mut u32, pixels) }
    };
    [at(0), at(1)]
}

fn run_child(mode: u8) -> i64 {
    check(rt::write_file(MODE_FILE, &[mode]) == Ok(1), "write child mode");
    let child = rt::spawn(CHILD).unwrap_or_else(|_| fail("spawn child"));
    match rt::wait(child) {
        Ok(status) => status as i64,
        Err(_) => fail("wait for child"),
    }
}

/// Lets the desktop reap an exited process (frames are freed in its housekeeping).
fn settle() {
    for _ in 0..20 {
        let _ = rt::sleep(25);
    }
}

fn main() -> ! {
    check(rt::version() == Ok(rt::ABI_VERSION), "ABI version");
    settle();
    let runs_before = shared_runs();
    let kib_before = shared_kib();

    // ---- handles and structures -------------------------------------------------
    let mut out = [0u8; SURFACE_INFO_BYTES];
    for handle in [0usize, 1_000_000, usize::MAX] {
        check(map_raw(handle, out.as_mut_ptr() as usize, out.len()) == -9, "map unknown handle");
        check(raw(n::SURFACE_UNMAP, handle, 0, 0, 0) == -9, "unmap unknown handle");
        let request = SurfacePresent { buffer: 0, flags: 0, x: 0, y: 0, w: 8, h: 8 };
        check(present_raw(handle, &request) == -9, "present unknown handle");
    }
    let handle = create(320, 240, "Surface isolation probe");
    for length in [0usize, 31, 33, 4096] {
        check(map_raw(handle, out.as_mut_ptr() as usize, length) == -22, "map wrong structure size");
    }
    for pointer in [0usize, 0xffff_ffff_8000_0000, 0x0000_8000_0000_0000, 0x5000_0000, usize::MAX - 31] {
        check(map_raw(handle, pointer, SURFACE_INFO_BYTES) == -14, "map invalid output pointer");
    }
    static READ_ONLY: [u8; 64] = [0; 64];
    check(map_raw(handle, READ_ONLY.as_ptr() as usize, SURFACE_INFO_BYTES) == -14, "map read-only output");
    check(shared_runs() == runs_before, "failed maps leave no surface behind");

    let mapped = rt::surface_map(handle).unwrap_or_else(|e| fail(&format!("map own window: {}", e.0)));
    check(mapped.is_consistent() && mapped.width == 320 && mapped.height == 240 && mapped.back == 1, "map reply describes the window");
    check(shared_runs() == runs_before + 1, "map creates exactly one run");
    let again = rt::surface_map(handle).unwrap_or_else(|_| fail("map again"));
    check(again == mapped, "map is idempotent");
    check(shared_runs() == runs_before + 1, "second map creates nothing");
    let [buffer0, buffer1] = buffers(&mapped);
    check(buffer0.iter().chain(buffer1.iter()).all(|&p| p == 0), "a fresh surface is zeroed");

    // ---- present validation -----------------------------------------------------
    let good = SurfacePresent { buffer: 1, flags: 0, x: 0, y: 0, w: 320, h: 240 };
    check(raw(n::SURFACE_PRESENT, handle, &good as *const _ as usize, SURFACE_PRESENT_BYTES - 1, 0) == -22, "present structure size");
    check(raw(n::SURFACE_PRESENT, handle, 0, SURFACE_PRESENT_BYTES, 0) == -14, "present null structure");
    check(
        raw(n::SURFACE_PRESENT, handle, READ_ONLY.as_ptr() as usize, SURFACE_PRESENT_BYTES, 0) == -22,
        "present all-zero structure (empty rectangle)",
    );
    for malformed in [
        SurfacePresent { buffer: 0, ..good },
        SurfacePresent { buffer: 2, ..good },
        SurfacePresent { buffer: u32::MAX, ..good },
        SurfacePresent { flags: 2, ..good },
        SurfacePresent { flags: u32::MAX, ..good },
        SurfacePresent { w: 0, ..good },
        SurfacePresent { h: 0, ..good },
        SurfacePresent { x: 1, ..good },
        SurfacePresent { y: 1, ..good },
        SurfacePresent { w: 321, ..good },
        SurfacePresent { h: 241, ..good },
        SurfacePresent { x: u32::MAX, w: 2, ..good },
        SurfacePresent { y: u32::MAX, h: 2, ..good },
        SurfacePresent { w: u32::MAX, h: u32::MAX, ..good },
    ] {
        check(present_raw(handle, &malformed) == -22, "present malformed buffer, flags or rectangle");
    }

    // ---- flip and synchronisation semantics ------------------------------------
    let pattern = |value: u32| move |index: usize| value ^ (index as u32).wrapping_mul(2654435761);
    let p1 = pattern(0x0011_2233);
    for (index, pixel) in buffer1.iter_mut().enumerate() {
        *pixel = p1(index);
    }
    let back = present_raw(handle, &good);
    check(back == 0, "full present returns the other buffer");
    check(buffer0.iter().enumerate().all(|(i, &p)| p == p1(i)), "the retired buffer was synchronised with the new front");
    // Present again against the same (now front) buffer: refused.
    check(present_raw(handle, &good) == -22, "cannot present the buffer that is already front");
    // Partial damage: only that rectangle is copied into the retiring buffer.
    let (rx, ry, rw, rh) = (8usize, 8usize, 16usize, 16usize);
    for (index, pixel) in buffer0.iter_mut().enumerate() {
        *pixel = 0xdead_0000 | (index as u32 & 0xffff);
    }
    let partial = SurfacePresent { buffer: 0, flags: 0, x: rx as u32, y: ry as u32, w: rw as u32, h: rh as u32 };
    check(present_raw(handle, &partial) == 1, "partial present returns the other buffer");
    let inside = |i: usize| (ry..ry + rh).contains(&(i / 320)) && (rx..rx + rw).contains(&(i % 320));
    check(
        buffer1.iter().enumerate().all(|(i, &p)| if inside(i) { p == (0xdead_0000 | (i as u32 & 0xffff)) } else { p == p1(i) }),
        "only the damaged rectangle was copied",
    );
    // A client that redraws everything skips the copy.
    for pixel in buffer1.iter_mut() {
        *pixel = 0x00ab_cdef;
    }
    let redrawn = SurfacePresent { buffer: 1, flags: PRESENT_FULL_REDRAW, ..good };
    check(present_raw(handle, &redrawn) == 0, "full-redraw present flips");
    check(buffer0.iter().any(|&p| p != 0x00ab_cdef), "full-redraw present does not copy into the retired buffer");

    // ---- mixing the two present paths, and kernel use of the mapping ------------
    let pixels = [0xffe9_9b32u32; 64];
    let tile = PresentSpec {
        x: 0,
        y: 0,
        w: 8,
        h: 8,
        stride: 8,
        format: ARGB8888,
        pixels: pixels.as_ptr() as u64,
        byte_len: size_of_val(&pixels) as u64,
    };
    check(
        raw(n::WINDOW_PRESENT, handle, &tile as *const _ as usize, size_of::<PresentSpec>(), 0) == -16,
        "copying present on a shared window is refused",
    );
    let inside_surface = mapped.addr as usize + 4096;
    check(
        raw(
            n::WINDOW_PRESENT,
            handle,
            &PresentSpec { pixels: inside_surface as u64, ..tile } as *const _ as usize,
            size_of::<PresentSpec>(),
            0,
        ) == -16,
        "copying present refused before it reads",
    );
    // Other system calls never treat the mapping as ordinary user memory.
    check(raw(n::WRITE, inside_surface, 16, 0, 0) == -14, "console write from a surface");
    check(raw(n::WINDOW_TITLE, handle, inside_surface, 4, 0) == -14, "title from a surface");
    check(raw(n::READ_FILE, "/etc/os-release".as_ptr() as usize, 15, inside_surface, 4096) == -14, "file read into a surface");
    check(raw(n::FREE, mapped.addr as usize, 1, 0, 0) == -22, "free of a surface");
    check(raw(n::READ_INPUT, inside_surface, 8, 0, 0) == -14, "input read into a surface");

    // ---- ownership: every other handle belongs to someone else ------------------
    for foreign in 1..96usize {
        if foreign == handle {
            continue;
        }
        let denied = |code: i64| code == -1 || code == -9;
        check(denied(map_raw(foreign, out.as_mut_ptr() as usize, out.len())), "foreign map");
        check(denied(present_raw(foreign, &SurfacePresent { buffer: 0, flags: 0, x: 0, y: 0, w: 8, h: 8 })), "foreign present");
        check(denied(raw(n::SURFACE_UNMAP, foreign, 0, 0, 0)), "foreign unmap");
    }

    // ---- unmap returns the window to copying -----------------------------------
    check(raw(n::SURFACE_UNMAP, handle, 0, 0, 0) == 0, "unmap");
    check(shared_runs() == runs_before, "unmap frees the run");
    check(raw(n::SURFACE_UNMAP, handle, 0, 0, 0) == -22, "second unmap refused");
    check(raw(n::WINDOW_PRESENT, handle, &tile as *const _ as usize, size_of::<PresentSpec>(), 0) == 0, "copying present works again");
    check(
        present_raw(handle, &SurfacePresent { buffer: 0, flags: 0, x: 0, y: 0, w: 8, h: 8 }) == -22,
        "shared present on a copying window",
    );
    let remapped = rt::surface_map(handle).unwrap_or_else(|_| fail("map after unmap"));
    check(remapped.is_consistent(), "map after unmap");

    // ---- destroy and use after destroy -----------------------------------------
    check(rt::window_destroy(handle).is_ok(), "destroy a shared window");
    check(shared_runs() == runs_before, "destroy frees the run");
    check(present_raw(handle, &good) == -9, "present after destroy");
    check(map_raw(handle, out.as_mut_ptr() as usize, out.len()) == -9, "map after destroy");
    check(raw(n::SURFACE_UNMAP, handle, 0, 0, 0) == -9, "unmap after destroy");

    // ---- rapid create / map / present / destroy, then no leak -------------------
    for round in 0..40u32 {
        let h = create(64 + (round % 7) * 32, 64 + (round % 5) * 24, "Surface churn");
        let info = rt::surface_map(h).unwrap_or_else(|_| fail("churn map"));
        let [b0, b1] = buffers(&info);
        b1[0] = round;
        b0[0] = !round;
        let request = SurfacePresent { buffer: info.back, flags: 0, x: 0, y: 0, w: 8, h: 8 };
        check(present_raw(h, &request) >= 0, "churn present");
        if round % 3 == 0 {
            check(raw(n::SURFACE_UNMAP, h, 0, 0, 0) == 0, "churn unmap");
        }
        check(rt::window_destroy(h).is_ok(), "churn destroy");
    }
    check(clean(runs_before, kib_before), "no frame leaks through the churn");

    // ---- quota: the budget is shared, a refusal changes nothing -----------------
    // Four full-HD windows cannot fit the surface budget, so some step must
    // refuse cleanly; the windows that exist keep working and everything is
    // returned afterwards.
    let spec = CreateSpec::new(1920, 1080, 5, "Surface budget").unwrap_or_else(|_| fail("budget spec"));
    let mut big = [0usize; 4];
    let (mut made, mut refused) = (0usize, false);
    for entry in &mut big {
        match rt::window_create(&spec) {
            Ok(handle) => {
                *entry = handle;
                made += 1;
            }
            Err(error) => {
                check(error.0 == -28 || error.0 == -12, "budget refusal on create is ENOSPC or ENOMEM");
                refused = true;
                break;
            }
        }
    }
    for &handle in &big[..made] {
        match rt::surface_map(handle) {
            Ok(_) => {}
            Err(error) => {
                check(error.0 == -28 || error.0 == -12, "budget refusal on map is ENOSPC or ENOMEM");
                refused = true;
                // The refused window keeps working through the copying path.
                check(
                    raw(n::WINDOW_PRESENT, handle, &tile as *const _ as usize, size_of::<PresentSpec>(), 0) == 0,
                    "a window refused a surface keeps copying",
                );
            }
        }
    }
    check(refused, "the surface budget is enforced");
    for &handle in &big[..made] {
        check(rt::window_destroy(handle).is_ok(), "destroy budget window");
    }
    check(clean(runs_before, kib_before), "budget windows leave no surface and no frame");

    // ---- processes that attack or die while holding a surface -------------------
    let status = run_child(b'x');
    check(status == 128 + 14, "executing from a surface faults (NX) and is contained");
    settle();
    check(clean(runs_before, kib_before), "NX attacker's surface is reclaimed");
    let status = run_child(b'd');
    check(status == 128 + 14, "touching a surface after destroying its window faults");
    settle();
    check(clean(runs_before, kib_before), "use-after-destroy child leaves nothing behind");
    let status = run_child(b'c');
    check(status == 128 + 6, "a client that crashes while presenting is contained");
    settle();
    check(clean(runs_before, kib_before), "crash while presenting leaves nothing behind");
    let status = run_child(b'e');
    check(status == 0, "a client that exits holding a surface exits cleanly");
    settle();
    check(clean(runs_before, kib_before), "exit with a mapped surface reclaims it");

    // A stale present (answered with SURFACE_STALE) is covered by the desktop's
    // resize path in the full scenario; the constant must at least be distinct
    // from any buffer index.
    check(SURFACE_STALE > 1, "stale marker cannot be mistaken for a buffer index");
    rt::print(
        "surface-probe PASS handles structures flips sync ownership kernel-access unmap churn quota nx use-after-destroy crash exit\n",
    );
    rt::exit(0)
}
