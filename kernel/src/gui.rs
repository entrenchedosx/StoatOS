//! Bounded graphical IPC. Users own private pixels; the compositor only sees
//! validated copies. No user pointer survives a syscall and no kernel surface
//! is mapped into an application's address space.

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use stoat_gfx::canvas::{Canvas, Surface};
use stoat_gfx::geom::{Point, Rect, Size};
use stoat_protocol::{CreateSpec, Event, PresentSpec, event_kind};

use crate::apps::AppKind;
use crate::memory::user::AddressSpace;
use crate::sync::SpinLock;

mod shared;

const MAX_WINDOWS: usize = 8;
const MAX_OWNER_WINDOWS: usize = 4;
const MAX_SURFACE_BYTES: usize = 32 * 1024 * 1024;
const MAX_CLIPBOARD: usize = 64 * 1024;
const EVENT_CAPACITY: usize = 64;
/// Destroyed handles reported to the desktop so it can close their native
/// windows immediately. Fixed size: `remove` also runs under the scheduler lock.
///
/// A fault-injection build shrinks the ring so the eviction path runs within a
/// single owner's quota; the Tick fallback must still close evicted windows.
#[cfg(feature = "fault-test-gui-attach")]
const CLOSED_CAPACITY: usize = 2;
#[cfg(not(feature = "fault-test-gui-attach"))]
const CLOSED_CAPACITY: usize = 16;
const EINVAL: i64 = -22;
const EFAULT: i64 = -14;
const ENOMEM: i64 = -12;
const EBADF: i64 = -9;
const EPERM: i64 = -1;
const EBUSY: i64 = -16;
/// Rows copied per compositor lock hold. Keeps one window's composition from
/// masking interrupts for a whole frame. Copying presents are tiled in v1 and
/// do not promise a whole-frame snapshot, so bands need no restart state; the
/// shared path has its own flip detection.
const PAINT_BAND_ROWS: i32 = 32;

struct UserWindow {
    handle: u64,
    owner: u64,
    kind: AppKind,
    title: String,
    /// The kernel's private copy of the client's pixels. Empty (0x0) while the
    /// window uses a shared-memory surface.
    surface: Surface,
    /// Size of the client area, whichever way its pixels are held.
    size: Size,
    /// Bytes charged against the surface budget for this window.
    bytes: usize,
    shared: Option<shared::SharedSurface>,
    revision: u64,
    pending: bool,
    events: VecDeque<Event>,
    overflows: u32,
    close_cancel_epoch: u64,
    damage: Rect,
}

struct Server {
    windows: Vec<UserWindow>,
    next_handle: u64,
    surface_bytes: usize,
    notices: Vec<Notification>,
    presents: u64,
    copied_pixels: u64,
    /// Presents through the shared-memory surface (a subset of `presents`).
    shared_presents: u64,
    /// Bytes the kernel copied for copying presents: the user's pixels into a
    /// kernel buffer and from there into the window's surface.
    copy_bytes: u64,
    /// Bytes copied to keep a retiring shared buffer equal to the new front one.
    sync_bytes: u64,
    /// Compositor reads of window pixels: how many, how long (microseconds of
    /// TSC time) and how many bytes reached the canvas.
    paints: u64,
    paint_micros: u64,
    paint_bytes: u64,
    closed: [u64; CLOSED_CAPACITY],
    closed_len: usize,
    /// Test-only: handles evicted from `closed` before the desktop drained it.
    /// Their native windows are closed by the client-tick fallback; counting
    /// the evictions proves that path ran.
    #[cfg(feature = "fault-test-gui-attach")]
    closed_evicted: u64,
}

/// Retired client and compositor surfaces kept zeroed for the next window.
/// Reusing them moves the clear out of the launch path and into the close,
/// where no user-visible startup is waiting on it. The pool is bounded by
/// bytes and entries, and only exact-size surfaces are reused.
struct SurfacePool {
    surfaces: Vec<Surface>,
    bytes: usize,
}

static SURFACE_POOL: SpinLock<SurfacePool> = SpinLock::new("surface-pool", SurfacePool { surfaces: Vec::new(), bytes: 0 });
const SURFACE_POOL_BYTES: usize = 6 * 1024 * 1024;
const SURFACE_POOL_ENTRIES: usize = 8;

/// Allocates a client or compositor surface, reusing a zeroed one of the same
/// size when one was retired at window close.
pub fn alloc_surface(width: i32, height: i32) -> Result<Surface, alloc::collections::TryReserveError> {
    if width > 0 && height > 0 {
        let mut pool = SURFACE_POOL.lock();
        if let Some(index) = pool.surfaces.iter().position(|surface| surface.width() == width && surface.height() == height) {
            let surface = pool.surfaces.remove(index);
            pool.bytes = pool.bytes.saturating_sub(surface.pixels().len() * 4);
            return Ok(surface);
        }
    }
    Surface::try_new(width, height)
}

/// Retires a surface after its window is gone. The pixels are cleared here,
/// before the surface can be handed to a different window.
pub fn recycle_surface(mut surface: Surface) {
    let bytes = surface.pixels().len() * 4;
    if bytes == 0 || bytes > SURFACE_POOL_BYTES {
        return;
    }
    surface.pixels_mut().fill(0);
    let mut pool = SURFACE_POOL.lock();
    if pool.surfaces.len() >= SURFACE_POOL_ENTRIES || pool.bytes + bytes > SURFACE_POOL_BYTES {
        return;
    }
    if pool.surfaces.try_reserve(1).is_ok() {
        pool.surfaces.push(surface);
        pool.bytes += bytes;
    }
}

static SERVER: SpinLock<Server> = SpinLock::new(
    "gui",
    Server {
        windows: Vec::new(),
        next_handle: 1,
        surface_bytes: 0,
        notices: Vec::new(),
        presents: 0,
        copied_pixels: 0,
        shared_presents: 0,
        copy_bytes: 0,
        sync_bytes: 0,
        paints: 0,
        paint_micros: 0,
        paint_bytes: 0,
        closed: [0; CLOSED_CAPACITY],
        closed_len: 0,
        #[cfg(feature = "fault-test-gui-attach")]
        closed_evicted: 0,
    },
);

pub struct Notification {
    pub title: String,
    pub message: String,
}

/// Window awaiting attachment to the native window manager.
pub struct PendingWindow {
    pub handle: u64,
    pub owner: u64,
    pub kind: AppKind,
    pub size: Size,
}

fn dimensions(width: u32, height: u32) -> Result<usize, i64> {
    if !(64..=1920).contains(&width) || !(64..=1080).contains(&height) {
        return Err(EINVAL);
    }
    Ok(width as usize * height as usize * 4)
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}
fn u64_at(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}
fn bytes_in(space: &AddressSpace, address: u64, length: usize) -> Result<Vec<u8>, i64> {
    if !space.validate(address, length, false) {
        return Err(EFAULT);
    }
    let mut data = Vec::new();
    data.try_reserve_exact(length).map_err(|_| ENOMEM)?;
    data.resize(length, 0);
    space.copy_in(address, &mut data).map_err(|_| EFAULT)?;
    Ok(data)
}

fn owned(server: &mut Server, pid: u64, handle: u64) -> Result<&mut UserWindow, i64> {
    let window = server.windows.iter_mut().find(|w| w.handle == handle).ok_or(EBADF)?;
    if window.owner != pid {
        return Err(EPERM);
    }
    Ok(window)
}

/// Called with the scheduler lock held. This function never acquires it, blocks,
/// calls back into process management, or trusts a raw user address.
pub fn syscall(pid: u64, space: &mut AddressSpace, number: u64, a: u64, b: u64, c: u64, d: u64) -> Result<i64, i64> {
    match number {
        16 => {
            if b != 112 {
                return Err(EINVAL);
            }
            let mut spec = [0u8; 112];
            space.copy_in(a, &mut spec).map_err(|_| EFAULT)?;
            let mut title_bytes = [0u8; 96];
            title_bytes.copy_from_slice(&spec[16..]);
            let create = CreateSpec {
                width: u32_at(&spec, 0),
                height: u32_at(&spec, 4),
                kind: u32_at(&spec, 8),
                flags: u32_at(&spec, 12),
                title: title_bytes,
            };
            create.validate().map_err(|_| EINVAL)?;
            let (width, height) = (create.width, create.height);
            let bytes = dimensions(width, height)?;
            // Resolve the stable GUI identities first. `ALL` is the launcher
            // list, not the complete identity table: arbitrary clients use
            // `EXTERNAL`, and the Image Viewer is launched by association
            // without a no-argument launcher entry.
            let kind = AppKind::from_client_kind(create.kind).ok_or(EINVAL)?;
            let title = create.title().map_err(|_| EINVAL)?;
            let title = String::from(if title.is_empty() { kind.name() } else { title });
            let mut server = SERVER.lock();
            if server.windows.len() >= MAX_WINDOWS
                || server.windows.iter().filter(|w| w.owner == pid).count() >= MAX_OWNER_WINDOWS
                || bytes > MAX_SURFACE_BYTES.saturating_sub(server.surface_bytes)
            {
                return Err(-28);
            }
            // Reserve before publishing a handle; malformed/OOM clients cannot
            // trigger the global allocation-failure handler through surfaces.
            server.windows.try_reserve(1).map_err(|_| ENOMEM)?;
            let mut events = VecDeque::new();
            events.try_reserve_exact(EVENT_CAPACITY).map_err(|_| ENOMEM)?;
            let surface = alloc_surface(width as i32, height as i32).map_err(|_| ENOMEM)?;
            let handle = server.next_handle;
            server.next_handle = server.next_handle.checked_add(1).ok_or(-28)?;
            server.surface_bytes += bytes;
            server.windows.push(UserWindow {
                handle,
                owner: pid,
                kind,
                title,
                surface,
                size: Size::new(width as i32, height as i32),
                bytes,
                shared: None,
                revision: 1,
                pending: true,
                events,
                overflows: 0,
                close_cancel_epoch: 0,
                damage: Rect::new(0, 0, width as i32, height as i32),
            });
            crate::log::info!("gui", "create pid={pid} handle={handle} client={width}x{height} kind={}", kind as u32);
            Ok(handle as i64)
        }
        17 => {
            let mapped = {
                let mut server = SERVER.lock();
                owned(&mut server, pid, a)?;
                remove(&mut server, a)
            };
            // The surface's frames return to the allocator once the caller's
            // own mapping of them is gone too.
            if let Some(run) = mapped {
                space.unmap_shared(run);
            }
            Ok(0)
        }
        18 => {
            if c != 40 {
                return Err(EINVAL);
            }
            let mut spec = [0u8; 40];
            space.copy_in(b, &mut spec).map_err(|_| EFAULT)?;
            let (x, y, width, height, stride, format) =
                (u32_at(&spec, 0), u32_at(&spec, 4), u32_at(&spec, 8), u32_at(&spec, 12), u32_at(&spec, 16), u32_at(&spec, 20));
            let (pixels, byte_len) = (u64_at(&spec, 24), u64_at(&spec, 32));
            let present = PresentSpec { x, y, w: width, h: height, stride, format, pixels, byte_len };
            {
                let mut server = SERVER.lock();
                let w = owned(&mut server, pid, a)?;
                if w.shared.is_some() {
                    // A window that draws into shared buffers presents with
                    // SURFACE_PRESENT; mixing the two would race the compositor.
                    return Err(EBUSY);
                }
                present.validate(w.surface.width() as u32, w.surface.height() as u32).map_err(|_| EINVAL)?;
            }
            // Validate the entire transfer before modifying compositor pixels: a
            // rejected pointer must leave the surface as it was, not half drawn.
            if !space.validate(pixels, byte_len as usize, false) {
                return Err(EFAULT);
            }
            let mut server = SERVER.lock();
            let w = owned(&mut server, pid, a)?;
            // The surface may have been replaced while the lock was released to
            // validate the user's pixels; never index with geometry checked earlier.
            if w.shared.is_some() {
                return Err(EBUSY);
            }
            present.validate(w.surface.width() as u32, w.surface.height() as u32).map_err(|_| EINVAL)?;
            // Copy each source row straight into the surface. Staging the whole
            // rectangle in a kernel buffer first cost one heap allocation and a
            // second full pass over it, and a whole-system-call duration is time
            // the CPU spends with interrupts masked.
            let dst_stride = w.surface.width() as usize;
            let surface = w.surface.pixels_mut();
            for row in 0..height as usize {
                let src = pixels + (row * stride as usize * 4) as u64;
                let dst_start = (y as usize + row) * dst_stride + x as usize;
                // Take the raw pointer so the borrow ends here: the byte slice
                // handed to `copy_in` must be the only live reference.
                let (dst_ptr, dst_len) = surface
                    .get_mut(dst_start..dst_start + width as usize)
                    .map(|pixels| (pixels.as_mut_ptr(), pixels.len()))
                    .ok_or(EINVAL)?;
                // SAFETY: the range was bounds-checked above and is `dst_len`
                // pixels long; nothing else references the surface here.
                let bytes = unsafe { core::slice::from_raw_parts_mut(dst_ptr.cast::<u8>(), dst_len * 4) };
                space.copy_in(src, bytes).map_err(|_| EFAULT)?;
                // SAFETY: as above; the byte view is no longer used, and client
                // surfaces are opaque, so user alpha cannot reveal stale
                // compositor contents beneath a window.
                for pixel in unsafe { core::slice::from_raw_parts_mut(dst_ptr, dst_len) } {
                    *pixel |= 0xff00_0000;
                }
            }
            w.revision = w.revision.wrapping_add(1);
            w.damage = w.damage.union(&Rect::new(x as i32, y as i32, width as i32, height as i32));
            server.presents = server.presents.saturating_add(1);
            crate::wm::note_presentation();
            server.copied_pixels = server.copied_pixels.saturating_add(width as u64 * height as u64);
            // One pass: the user's rows are read and the surface is written.
            server.copy_bytes = server.copy_bytes.saturating_add(byte_len);
            Ok(0)
        }
        19 => {
            if c != 32 {
                return Err(EINVAL);
            }
            if !space.validate(b, 32, true) {
                return Err(EFAULT);
            }
            let mut server = SERVER.lock();
            let w = owned(&mut server, pid, a)?;
            let Some(event) = w.events.front() else {
                crate::drag::note_event_read(a, None);
                return Ok(0);
            };
            let popped_kind = event.kind;
            let words =
                [event.kind, event.flags, event.a as u32, event.b as u32, event.c as u32, event.d as u32, event.text, event.reserved];
            let mut bytes = [0u8; 32];
            for (n, value) in words.into_iter().enumerate() {
                bytes[n * 4..n * 4 + 4].copy_from_slice(&value.to_le_bytes());
            }
            space.copy_out(b, &bytes).map_err(|_| EFAULT)?;
            w.events.pop_front();
            crate::drag::note_event_read(a, Some(popped_kind));
            Ok(1)
        }
        20 => {
            if c >= 96 {
                return Err(EINVAL);
            }
            let data = bytes_in(space, b, c as usize)?;
            let title = core::str::from_utf8(&data).map_err(|_| EINVAL)?;
            if title.contains('\0') {
                return Err(EINVAL);
            }
            let mut server = SERVER.lock();
            let w = owned(&mut server, pid, a)?;
            w.title.clear();
            w.title.push_str(title);
            crate::log::info!("wm", "title window {} {:?}", w.handle, w.title);
            w.revision = w.revision.wrapping_add(1);
            Ok(0)
        }
        21 => {
            if b > MAX_CLIPBOARD as u64 {
                return Err(EINVAL);
            }
            let data = bytes_in(space, a, b as usize)?;
            let text = core::str::from_utf8(&data).map_err(|_| EINVAL)?;
            crate::clipboard::set(text);
            Ok(0)
        }
        22 => {
            if b > MAX_CLIPBOARD as u64 {
                return Err(EINVAL);
            }
            if !space.validate(a, b as usize, true) {
                return Err(EFAULT);
            }
            let text = crate::clipboard::get();
            if text.len() > b as usize {
                return Err(-28);
            }
            space.copy_out(a, text.as_bytes()).map_err(|_| EFAULT)?;
            Ok(text.len() as i64)
        }
        39 => {
            let mut server = SERVER.lock();
            let w = owned(&mut server, pid, a)?;
            w.close_cancel_epoch = w.close_cancel_epoch.wrapping_add(1);
            Ok(0)
        }
        54 => {
            if c > MAX_CLIPBOARD as u64 || d > 1 {
                return Err(EINVAL);
            }
            {
                let mut server = SERVER.lock();
                owned(&mut server, pid, a)?;
            }
            let data = bytes_in(space, b, c as usize)?;
            let payload = core::str::from_utf8(&data).map_err(|_| EINVAL)?;
            crate::drag::begin(pid, a, payload, d == 1).map(|()| 0)
        }
        55 => {
            if c > MAX_CLIPBOARD as u64 || !space.validate(b, c as usize, true) {
                return Err(EFAULT);
            }
            {
                let mut server = SERVER.lock();
                owned(&mut server, pid, a)?;
            }
            let Some(payload) = crate::drag::get(a) else { return Err(-11) };
            if payload.len() > c as usize {
                return Err(-28);
            }
            space.copy_out(b, payload.as_bytes()).map_err(|_| EFAULT)?;
            Ok(payload.len() as i64)
        }
        56 => {
            {
                let mut server = SERVER.lock();
                owned(&mut server, pid, a)?;
            }
            if !crate::drag::cancel_source(a) {
                return Err(EBUSY);
            }
            Ok(0)
        }
        43 => shared::map(pid, space, a, b, c),
        44 => shared::present(pid, space, a, b, c),
        45 => shared::unmap(pid, space, a),
        _ => Err(-38),
    }
}

/// Removes a window and releases the window server's hold on its pixels. If the
/// client still has a shared surface mapped, returns that run: the caller drops
/// the client's mapping (the frames are freed when that last reference goes).
fn remove(server: &mut Server, handle: u64) -> Option<crate::memory::shared::RunId> {
    let mut mapped = None;
    if let Some(index) = server.windows.iter().position(|w| w.handle == handle) {
        let mut w = server.windows.remove(index);
        server.surface_bytes -= w.bytes;
        mapped = shared::release(&mut w);
        if let Ok(empty) = Surface::try_new(0, 0) {
            let surface = core::mem::replace(&mut w.surface, empty);
            recycle_surface(surface);
        }
        // Queue the handle for the desktop, which closes the native window. A
        // full queue drops the oldest entry: the Tick cleanup remains a
        // fallback, so no window can survive a destroyed surface.
        if server.closed_len == CLOSED_CAPACITY {
            server.closed.copy_within(1.., 0);
            server.closed_len -= 1;
            #[cfg(feature = "fault-test-gui-attach")]
            {
                server.closed_evicted += 1;
            }
        }
        server.closed[server.closed_len] = handle;
        server.closed_len += 1;
        crate::log::info!("gui", "destroy pid={} handle={handle} bytes_remaining={}", w.owner, server.surface_bytes);
    }
    mapped
}

/// Reclaims every window of an exiting process. Abnormal exits (anything but a
/// clean status or an explicit kill) surface as a native notification. The name
/// comes from a window the process owned or, for an application the desktop
/// launched (`app_kind`) that died before creating one, from that launch, so a
/// failed start is never silent. Identity is captured before the surface is
/// released; this never calls process management, wakes a task, or blocks, so
/// it is safe under the scheduler lock.
pub fn owner_exit_with_status(pid: u64, status: i64, app_kind: Option<u32>) {
    let mut server = SERVER.lock();
    if status != 0 && status != 137 {
        let window = server
            .windows
            .iter()
            .find(|w| w.owner == pid)
            .map(|w| (String::from(if w.kind == AppKind::External { w.title.as_str() } else { w.kind.name() }), true));
        let launched = app_kind.and_then(AppKind::from_client_kind).map(|kind| (kind.name(), false));
        let launched = launched.map(|(name, reported)| (String::from(name), reported));
        match window.or(launched) {
            Some((name, true)) => {
                push_notice(&mut server, &format!("{name} stopped"), &format!("The program stopped unexpectedly (code {status})."))
            }
            Some((name, false)) => {
                push_notice(&mut server, &format!("Couldn't open {name}"), &format!("The program stopped while starting (code {status})."))
            }
            None => {}
        }
    }
    while let Some(handle) = server.windows.iter().find(|w| w.owner == pid).map(|w| w.handle) {
        remove(&mut server, handle);
    }
}

fn push_notice(server: &mut Server, title: &str, message: &str) {
    if server.notices.len() == 8 {
        server.notices.remove(0);
    }
    if server.notices.try_reserve(1).is_err() {
        return;
    }
    let bounded = |text: &str, max: usize| {
        let mut end = text.len().min(max);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        String::from(&text[..end])
    };
    server.notices.push(Notification { title: bounded(title, 64), message: bounded(message, 180) });
}

pub fn notify(title: &str, message: &str) {
    push_notice(&mut SERVER.lock(), title, message);
}
pub fn take_notifications() -> Vec<Notification> {
    core::mem::take(&mut SERVER.lock().notices)
}

/// Bytes held by kernel copies of client surfaces, and how many there are.
pub fn surface_totals() -> (usize, usize) {
    let server = SERVER.lock();
    (server.surface_bytes, server.windows.len())
}

/// Live counters for `/sys/gui`.
pub fn status_text() -> String {
    let server = SERVER.lock();
    let (shared_runs, shared_frames, shared_peak, shared_created, shared_freed) = crate::memory::shared::stats();
    let mut text = format!(
        "windows={} limit={}\nper_process_limit={}\nsurface_bytes={} budget={}\npresents={}\ncopied_pixels={}\nqueued_notices={}\n",
        server.windows.len(),
        MAX_WINDOWS,
        MAX_OWNER_WINDOWS,
        server.surface_bytes,
        MAX_SURFACE_BYTES,
        server.presents,
        server.copied_pixels,
        server.notices.len()
    );
    text += &format!(
        "presents_shared={}\npresent_copy_bytes={}\npresent_sync_bytes={}\ncompose_paints={}\ncompose_us={}\ncompose_bytes={}\n\
         shared_windows={}\nshared_runs={shared_runs}\nshared_kib={}\nshared_peak_kib={}\nshared_created={shared_created}\nshared_freed={shared_freed}\n",
        server.shared_presents,
        server.copy_bytes,
        server.sync_bytes,
        server.paints,
        server.paint_micros,
        server.paint_bytes,
        server.windows.iter().filter(|w| w.shared.is_some()).count(),
        shared_frames * 4,
        shared_peak * 4,
    );
    #[cfg(feature = "fault-test-gui-attach")]
    {
        text += &format!("closed_evicted={}\n", server.closed_evicted);
    }
    for w in &server.windows {
        text += &format!(
            "handle={} owner={} kind={} size={}x{} queued_events={} dropped_events={} backing={} bytes={}\n",
            w.handle,
            w.owner,
            w.kind as u32,
            w.size.w,
            w.size.h,
            w.events.len(),
            w.overflows,
            if w.shared.is_some() { "shared" } else { "copy" },
            w.bytes
        );
    }
    text
}

/// Tells every window that desktop settings of revision `generation` are in force.
pub fn broadcast_settings_changed(generation: u64) {
    let handles: Vec<u64> = SERVER.lock().windows.iter().map(|w| w.handle).collect();
    for handle in handles {
        enqueue_event(handle, Event::settings_changed(generation as u32));
    }
}

pub fn destroy_local(handle: u64) {
    let (owner, mapped) = {
        let mut server = SERVER.lock();
        let owner = server.windows.iter().find(|w| w.handle == handle).map(|w| w.owner);
        (owner, remove(&mut server, handle))
    };
    // The window is gone but its client may live on with the surface mapped;
    // release that mapping so the frames are not held until the client exits.
    if let (Some(owner), Some(run)) = (owner, mapped) {
        crate::process::release_surface_mapping(owner, run);
    }
}
pub fn exists(handle: u64) -> bool {
    SERVER.lock().windows.iter().any(|w| w.handle == handle)
}

/// Handles whose surfaces were destroyed since the last call. The desktop
/// closes their native windows; the remote-app Tick check remains a fallback
/// if this allocation fails.
pub fn take_closed() -> Vec<u64> {
    let mut server = SERVER.lock();
    let count = server.closed_len;
    let mut out = Vec::new();
    if out.try_reserve_exact(count).is_err() {
        return out;
    }
    out.extend_from_slice(&server.closed[..count]);
    server.closed_len = 0;
    out
}

/// Scheduler uses this before sleeping with interrupts masked. Checking under
/// its existing lock makes the subsequent blocked-state transition atomic.
pub fn has_events(pid: u64, handle: u64) -> Result<bool, i64> {
    Ok(!owned(&mut SERVER.lock(), pid, handle)?.events.is_empty())
}

pub fn take_pending() -> Vec<PendingWindow> {
    let mut server = SERVER.lock();
    server
        .windows
        .iter_mut()
        .filter(|w| w.pending)
        .map(|w| {
            w.pending = false;
            PendingWindow { handle: w.handle, owner: w.owner, kind: w.kind, size: w.size }
        })
        .collect()
}

/// Focus, input, close and resize producers are desktop code. Always drop the
/// GUI lock before waking a scheduler task (opposite syscall acquisition order).
pub fn enqueue_event(handle: u64, event: Event) {
    let pid = {
        let mut server = SERVER.lock();
        let Some(w) = server.windows.iter_mut().find(|w| w.handle == handle) else { return };
        // Consecutive motion/resize messages are replaceable; keys and buttons
        // remain ordered. On overflow notify clients to reset capture/modifiers.
        if matches!(event.kind, event_kind::POINTER | event_kind::RESIZE)
            && (event.kind != event_kind::POINTER || event.c == 0)
            && let Some(last) = w.events.back_mut()
            && last.kind == event.kind
            && (event.kind != event_kind::POINTER || last.c == 0)
        {
            *last = event;
        } else {
            if w.events.len() >= EVENT_CAPACITY {
                w.overflows = w.overflows.saturating_add(w.events.len() as u32);
                w.events.clear();
                w.events.push_back(Event::overflow(w.overflows));
            }
            w.events.push_back(event);
        }
        w.owner
    };
    crate::process::wake_gui(pid);
}

/// Reallocation remains subject to the same global quota as initial creation.
/// Failed resize keeps the previous pixels and reports the usable size back.
pub fn resize(handle: u64, requested: Size) {
    let actual = {
        let mut server = SERVER.lock();
        let Some(index) = server.windows.iter().position(|w| w.handle == handle) else { return };
        let old = server.windows[index].size;
        if old == requested {
            return;
        }
        if let Some(actual) = shared::resize(&mut server, index, requested) {
            actual
        } else {
            let old_bytes = server.windows[index].bytes;
            let replacement = dimensions(requested.w as u32, requested.h as u32)
                .ok()
                .filter(|&bytes| bytes <= MAX_SURFACE_BYTES - server.surface_bytes + old_bytes)
                .and_then(|bytes| Surface::try_new(requested.w, requested.h).ok().map(|surface| (bytes, surface)));
            if let Some((bytes, surface)) = replacement {
                server.surface_bytes = server.surface_bytes - old_bytes + bytes;
                let w = &mut server.windows[index];
                let old_surface = core::mem::replace(&mut w.surface, surface);
                recycle_surface(old_surface);
                w.size = requested;
                w.bytes = bytes;
                w.revision = w.revision.wrapping_add(1);
                w.damage = Rect::new(0, 0, requested.w, requested.h);
                requested
            } else {
                old
            }
        }
    };
    enqueue_event(handle, Event::resize(actual.w as u32, actual.h as u32));
}

pub fn revision(handle: u64) -> Option<u64> {
    SERVER.lock().windows.iter().find(|w| w.handle == handle).map(|w| w.revision)
}
pub fn title(handle: u64) -> Option<String> {
    SERVER.lock().windows.iter().find(|w| w.handle == handle).map(|w| w.title.clone())
}

pub fn close_cancel_epoch(handle: u64) -> Option<u64> {
    SERVER.lock().windows.iter().find(|w| w.handle == handle).map(|w| w.close_cancel_epoch)
}

pub fn take_damage(handle: u64) -> Option<Rect> {
    let mut server = SERVER.lock();
    let w = server.windows.iter_mut().find(|w| w.handle == handle)?;
    if w.damage.is_empty() { None } else { Some(core::mem::replace(&mut w.damage, Rect::new(0, 0, 0, 0))) }
}

pub fn paint(handle: u64, canvas: &mut Canvas) {
    if shared::paint(handle, canvas) {
        return;
    }
    let started = crate::time::tsc_now();
    let (mut row, mut painted, mut found) = (0, 0u64, false);
    // Copy a band, drop the lock, repeat. A copying present always takes the
    // lock, so one present can never be interleaved with a band; it can only
    // land between bands. v1 copy presents are already tile-visible, so there
    // is no whole-frame atomicity to preserve here.
    loop {
        let server = SERVER.lock();
        let Some(w) = server.windows.iter().find(|w| w.handle == handle) else { break };
        found = true;
        if w.shared.is_some() {
            // The client switched to a shared surface; the next composition
            // uses shared::paint. Do not read the now-empty private surface.
            break;
        }
        let height = w.size.h;
        if row >= height {
            break;
        }
        let rows = PAINT_BAND_ROWS.min(height - row);
        let band = Rect::new(0, row, w.size.w, rows);
        canvas.blit_opaque(&w.surface, band, Point::new(0, row));
        painted += canvas.visible_local().intersection(&band).area().max(0) as u64 * 4;
        row += rows;
        drop(server);
    }
    if found {
        let mut server = SERVER.lock();
        server.paints = server.paints.saturating_add(1);
        server.paint_micros = server.paint_micros.saturating_add(crate::time::tsc_micros_since(started));
        server.paint_bytes = server.paint_bytes.saturating_add(painted);
    }
}
