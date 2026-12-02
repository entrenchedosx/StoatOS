//! Shared-memory window surfaces (GUI v1 extension).
//!
//! A client may ask the kernel to back a window with two pixel buffers that
//! both the client and the compositor see, instead of copying every frame
//! through a system call. The protocol:
//!
//! * `SURFACE_MAP` allocates one physically contiguous, zeroed run holding two
//!   equal buffers and maps it into the client (user, read/write, never
//!   executable). The reply names the buffer the client may draw into (the
//!   *back* buffer).
//! * The compositor only ever reads the *front* buffer, and the client only ever
//!   draws into the *back* buffer, so a frame being drawn is never shown.
//! * `SURFACE_PRESENT` names the buffer the client finished and the damaged
//!   rectangle. The kernel validates both, makes that buffer the front one
//!   (an O(1) flip), records the damage and returns the new back buffer. By
//!   default it first copies the damaged rectangle into the buffer being
//!   retired so the back buffer always holds the last frame; a client that
//!   redraws everything each frame says so and skips that copy.
//! * The compositor reads the front buffer in bands, taking the window-server
//!   lock for each. A flip between bands restarts the read, so one composed
//!   frame never mixes two presented frames (on one CPU the client cannot run
//!   while a band is copied, so it cannot write the buffer being read).
//! * A resize gives the window a new run; the client's old mapping stays valid
//!   (its own reference keeps the frames alive) until it maps again, and
//!   presents against it are answered with `SURFACE_STALE` and ignored.
//!
//! Pointers into a mapped surface are never accepted by other system calls (the
//! kernel does not treat the mapping as ordinary user memory), and the frames
//! are returned to the allocator only after the window and every mapping have
//! released them.

use stoat_gfx::canvas::{Canvas, Surface};
use stoat_gfx::geom::{Point, Rect, Size};
use stoat_protocol::{
    PRESENT_FULL_REDRAW, SURFACE_BUFFERS, SURFACE_INFO_BYTES, SURFACE_PRESENT_BYTES, SURFACE_STALE, SurfaceInfo, SurfacePresent,
};

use super::{EBADF, EFAULT, EINVAL, ENOMEM, EPERM, MAX_SURFACE_BYTES, SERVER, Server, UserWindow, dimensions};
use crate::memory::shared::{self, RunId};
use crate::memory::user::{AddressSpace, SharedMapError};

/// First user address used for surface mappings, and the room each one gets
/// (two 1920x1080 buffers fit in one slot).
const BASE: u64 = 0x4000_0000;
const SLOT_BYTES: u64 = 0x0100_0000;
const SLOTS: u64 = 8;
/// Rows the compositor copies per lock hold: bounds how long interrupts stay off.
const BAND_ROWS: i32 = 32;
/// A flip during a compose restarts it; after this many the frame is finished
/// from whatever is front and the window is repainted next frame.
const MAX_RESTARTS: u32 = 3;
const ENOSPC: i64 = -28;

/// What the window server remembers about a shared surface.
pub(super) struct SharedSurface {
    run: RunId,
    /// Pixels per buffer (width * height); the buffers are `buffer_pixels` apart
    /// rounded up to a whole page, which is `buffer_stride` pixels.
    buffer_pixels: usize,
    buffer_stride: usize,
    /// Buffer (0 or 1) the compositor reads.
    front: u32,
    /// Increments at every flip; lets the compositor notice one mid-read.
    flips: u64,
    /// The run the client currently has mapped and where, if any. It differs
    /// from `run` after a resize until the client maps again.
    client: Option<(RunId, u64)>,
}

impl SharedSurface {
    fn front_range(&self) -> core::ops::Range<usize> {
        let start = self.front as usize * self.buffer_stride;
        start..start + self.buffer_pixels
    }
}

/// Pages in one buffer of a `width` x `height` surface, rounded up to a page.
fn buffer_pages(width: u32, height: u32) -> usize {
    (width as usize * height as usize * 4).div_ceil(4096)
}

/// Bytes charged against the surface budget for a shared surface of this size.
fn shared_bytes(width: u32, height: u32) -> usize {
    SURFACE_BUFFERS as usize * buffer_pages(width, height) * 4096
}

fn map_into(space: &mut AddressSpace, run: RunId, pages: usize) -> Result<u64, i64> {
    for slot in 0..SLOTS {
        let address = BASE + slot * SLOT_BYTES;
        match space.map_shared(address, run, pages) {
            Ok(()) => return Ok(address),
            Err(SharedMapError::Overlap) => {}
            Err(SharedMapError::OutOfMemory) => return Err(ENOMEM),
            Err(SharedMapError::Invalid) => return Err(EINVAL),
        }
    }
    Err(ENOSPC)
}

fn info_for(window: &UserWindow, surface: &SharedSurface, address: u64) -> SurfaceInfo {
    SurfaceInfo {
        addr: address,
        width: window.size.w as u32,
        height: window.size.h as u32,
        stride: window.size.w as u32,
        buffers: SURFACE_BUFFERS,
        back: 1 - surface.front,
        buffer_bytes: (surface.buffer_stride * 4) as u32,
    }
}

fn write_info(space: &AddressSpace, out: u64, info: &SurfaceInfo) -> Result<(), i64> {
    space.copy_out(out, &info.to_bytes()).map_err(|_| EFAULT)
}

/// `SURFACE_MAP(handle, out, len)`: gives the window a shared surface (once) and
/// maps its current run into the caller, replacing a stale mapping left by a
/// resize. Writes a [`SurfaceInfo`] to `out`. Idempotent.
pub(super) fn map(pid: u64, space: &mut AddressSpace, handle: u64, out: u64, len: u64) -> Result<i64, i64> {
    if len != SURFACE_INFO_BYTES as u64 {
        return Err(EINVAL);
    }
    // Everything the reply needs is checked before any state changes.
    if !space.validate(out, SURFACE_INFO_BYTES, true) {
        return Err(EFAULT);
    }
    let mut server = SERVER.lock();
    let index = owned_index(&server, pid, handle)?;
    let (width, height) = (server.windows[index].size.w as u32, server.windows[index].size.h as u32);
    let pages = buffer_pages(width, height) * SURFACE_BUFFERS as usize;

    if server.windows[index].shared.is_none() {
        let old_bytes = server.windows[index].bytes;
        let new_bytes = shared_bytes(width, height);
        if new_bytes > MAX_SURFACE_BYTES.saturating_sub(server.surface_bytes) + old_bytes {
            return Err(ENOSPC);
        }
        let run = shared::create(pages).ok_or(ENOMEM)?;
        let address = match map_into(space, run, pages) {
            Ok(address) => address,
            Err(error) => {
                shared::release(run);
                return Err(error);
            }
        };
        // Commit: the kernel's private copy is no longer needed.
        server.surface_bytes = server.surface_bytes - old_bytes + new_bytes;
        let window = &mut server.windows[index];
        window.bytes = new_bytes;
        window.surface = Surface::new(0, 0);
        let buffer_pixels = width as usize * height as usize;
        window.shared = Some(SharedSurface {
            run,
            buffer_pixels,
            buffer_stride: pages / SURFACE_BUFFERS as usize * 1024,
            front: 0,
            flips: 0,
            client: Some((run, address)),
        });
        let info = info_for(&server.windows[index], server.windows[index].shared.as_ref().unwrap(), address);
        write_info(space, out, &info)?;
        crate::log::info!("gui", "shared surface pid={pid} handle={handle} {width}x{height} run={pages} pages");
        return Ok(0);
    }

    let (run, mapped) = {
        let shared = server.windows[index].shared.as_ref().unwrap();
        (shared.run, shared.client)
    };
    let address = match mapped {
        Some((mapped_run, address)) if mapped_run == run => address,
        stale => {
            // Map the current run before dropping the old mapping: a failure
            // leaves the client with what it had.
            let address = map_into(space, run, pages)?;
            if let Some((old, _)) = stale {
                space.unmap_shared(old);
            }
            server.windows[index].shared.as_mut().unwrap().client = Some((run, address));
            address
        }
    };
    let info = info_for(&server.windows[index], server.windows[index].shared.as_ref().unwrap(), address);
    write_info(space, out, &info)?;
    Ok(0)
}

fn owned_index(server: &Server, pid: u64, handle: u64) -> Result<usize, i64> {
    let index = server.windows.iter().position(|w| w.handle == handle).ok_or(EBADF)?;
    if server.windows[index].owner != pid {
        return Err(EPERM);
    }
    Ok(index)
}

/// `SURFACE_PRESENT(handle, spec, len)`: flips the finished buffer to the front.
/// Returns the buffer to draw into next, or [`SURFACE_STALE`] if the client's
/// mapping predates a resize (nothing is changed).
pub(super) fn present(pid: u64, space: &AddressSpace, handle: u64, spec: u64, len: u64) -> Result<i64, i64> {
    if len != SURFACE_PRESENT_BYTES as u64 {
        return Err(EINVAL);
    }
    let mut raw = [0u8; SURFACE_PRESENT_BYTES];
    space.copy_in(spec, &mut raw).map_err(|_| EFAULT)?;
    let request = SurfacePresent::from_bytes(&raw);
    let mut server = SERVER.lock();
    let index = owned_index(&server, pid, handle)?;
    let size = server.windows[index].size;
    let window = &mut server.windows[index];
    let Some(surface) = window.shared.as_mut() else { return Err(EINVAL) };
    if surface.client.map(|(run, _)| run) != Some(surface.run) {
        return Ok(SURFACE_STALE);
    }
    request.validate(size.w as u32, size.h as u32).map_err(|_| EINVAL)?;
    let rect = Rect::new(request.x as i32, request.y as i32, request.w as i32, request.h as i32);
    // The client may only finish the buffer it was handed.
    if request.buffer != 1 - surface.front {
        return Err(EINVAL);
    }
    let mut copied = 0u64;
    if request.flags & PRESENT_FULL_REDRAW == 0 {
        // Keep the retiring buffer equal to the new front for the damaged area.
        // SAFETY: the window holds a reference to the run; on one CPU the client
        // cannot run while this system call does, so nothing writes the memory
        // concurrently.
        if let Some(pixels) = unsafe { shared::pixels_mut(surface.run) } {
            let stride = surface.buffer_stride;
            let (low, high) = pixels.split_at_mut(stride);
            let (from, to) = if request.buffer == 0 { (low, high) } else { (high, low) };
            let width = size.w as usize;
            if rect.x == 0 && rect.w as usize == width {
                // A full-width damage band is contiguous in both buffers, so
                // one memcpy replaces one copy per row. A full present is the
                // common case for a client that does not track damage.
                let start = rect.y as usize * width;
                let end = rect.bottom() as usize * width;
                to[start..end].copy_from_slice(&from[start..end]);
            } else {
                for row in rect.y..rect.bottom() {
                    let start = row as usize * width + rect.x as usize;
                    let end = start + rect.w as usize;
                    to[start..end].copy_from_slice(&from[start..end]);
                }
            }
            copied = rect.w as u64 * rect.h as u64 * 4;
        }
    }
    surface.front = request.buffer;
    surface.flips += 1;
    let back = 1 - surface.front;
    window.revision = window.revision.wrapping_add(1);
    window.damage = window.damage.union(&rect);
    server.presents = server.presents.saturating_add(1);
    crate::wm::note_presentation();
    server.shared_presents = server.shared_presents.saturating_add(1);
    server.sync_bytes = server.sync_bytes.saturating_add(copied);
    Ok(i64::from(back))
}

/// `SURFACE_UNMAP(handle)`: returns the window to the copying path and releases
/// the shared frames. The kernel's private surface is allocated first, so
/// failure changes nothing.
pub(super) fn unmap(pid: u64, space: &mut AddressSpace, handle: u64) -> Result<i64, i64> {
    let mut server = SERVER.lock();
    let index = owned_index(&server, pid, handle)?;
    if server.windows[index].shared.is_none() {
        return Err(EINVAL);
    }
    let size = server.windows[index].size;
    let bytes = dimensions(size.w as u32, size.h as u32)?;
    let replacement = Surface::try_new(size.w, size.h).map_err(|_| ENOMEM)?;
    let window = &mut server.windows[index];
    let surface = window.shared.take().unwrap();
    let old_bytes = core::mem::replace(&mut window.bytes, bytes);
    window.surface = replacement;
    window.revision = window.revision.wrapping_add(1);
    window.damage = Rect::new(0, 0, size.w, size.h);
    server.surface_bytes = server.surface_bytes - old_bytes + bytes;
    if let Some((mapped, _)) = surface.client {
        space.unmap_shared(mapped);
    }
    shared::release(surface.run);
    Ok(0)
}

/// Drops the window's own reference to its run and reports the mapping the
/// client still holds, which the caller must release in the client's space.
/// Called when a window is removed.
pub(super) fn release(window: &mut UserWindow) -> Option<RunId> {
    let surface = window.shared.take()?;
    shared::release(surface.run);
    surface.client.map(|(run, _)| run)
}

/// Gives a shared window a new run for `requested`. Returns the size now in
/// force, or `None` if the window is not shared. The previous front buffer's
/// overlapping area carries over so the window does not flash. On failure the
/// old surface and size are kept.
pub(super) fn resize(server: &mut Server, index: usize, requested: Size) -> Option<Size> {
    server.windows[index].shared.as_ref()?;
    let old_size = server.windows[index].size;
    let old_bytes = server.windows[index].bytes;
    let (width, height) = (requested.w as u32, requested.h as u32);
    let fits = dimensions(width, height).is_ok()
        && shared_bytes(width, height) <= MAX_SURFACE_BYTES.saturating_sub(server.surface_bytes) + old_bytes;
    let pages = buffer_pages(width, height) * SURFACE_BUFFERS as usize;
    let Some(run) = fits.then(|| shared::create(pages)).flatten() else { return Some(old_size) };
    let new_bytes = shared_bytes(width, height);
    server.surface_bytes = server.surface_bytes - old_bytes + new_bytes;
    let window = &mut server.windows[index];
    let old = window.shared.take().unwrap();
    let stride = pages / SURFACE_BUFFERS as usize * 1024;
    // SAFETY: both runs are alive (the old one is released below) and distinct;
    // nothing else runs while the window-server lock is held on one CPU.
    unsafe {
        if let (Some(from), Some(to)) = (shared::pixels(old.run), shared::pixels_mut(run)) {
            let (columns, rows) = (old_size.w.min(requested.w) as usize, old_size.h.min(requested.h) as usize);
            let source = &from[old.front_range()];
            for row in 0..rows {
                to[row * requested.w as usize..row * requested.w as usize + columns]
                    .copy_from_slice(&source[row * old_size.w as usize..row * old_size.w as usize + columns]);
            }
        }
    }
    window.shared = Some(SharedSurface {
        run,
        buffer_pixels: width as usize * height as usize,
        buffer_stride: stride,
        front: 0,
        flips: old.flips + 1,
        client: old.client,
    });
    window.size = requested;
    window.bytes = new_bytes;
    window.revision = window.revision.wrapping_add(1);
    window.damage = Rect::new(0, 0, requested.w, requested.h);
    shared::release(old.run);
    Some(requested)
}

/// Draws a shared window's front buffer into `canvas`. Returns false if the
/// window is not shared (the caller then uses the kernel's private surface).
pub(super) fn paint(handle: u64, canvas: &mut Canvas) -> bool {
    let started = crate::time::tsc_now();
    let (run, mut flips, base, pages) = {
        let server = SERVER.lock();
        let Some(window) = server.windows.iter().find(|w| w.handle == handle) else { return true };
        let Some(surface) = window.shared.as_ref() else { return false };
        // A reference keeps the frames valid while the lock is released between bands.
        if !shared::retain(surface.run) {
            return true;
        }
        let Some((base, pages)) = shared::extent(surface.run) else {
            shared::release(surface.run);
            return true;
        };
        (surface.run, surface.flips, base, pages)
    };
    // A live run's base and size never change, so look them up once instead of
    // taking the shared-frame table lock for every band. SAFETY: the reference
    // taken above keeps every page allocated and mapped by the direct map.
    let pixels =
        unsafe { core::slice::from_raw_parts(crate::memory::phys_to_virt(x86_64::PhysAddr::new(base)).as_ptr::<u32>(), pages * 4096 / 4) };
    let (mut row, mut restarts, mut painted) = (0, 0, 0u64);
    loop {
        let server = SERVER.lock();
        let Some(window) = server.windows.iter().find(|w| w.handle == handle) else { break };
        let Some(surface) = window.shared.as_ref() else { break };
        if surface.run != run {
            // Replaced by a resize; the new surface is already marked damaged.
            break;
        }
        let (width, height) = (window.size.w, window.size.h);
        if row >= height {
            break;
        }
        if surface.flips != flips {
            if restarts < MAX_RESTARTS {
                (flips, row, restarts) = (surface.flips, 0, restarts + 1);
                continue;
            }
            flips = surface.flips;
        }
        let rows = BAND_ROWS.min(height - row);
        let start = surface.front as usize * surface.buffer_stride;
        canvas.blit_pixels_opaque(
            &pixels[start..start + surface.buffer_pixels],
            width,
            height,
            Rect::new(0, row, width, rows),
            Point::new(0, row),
        );
        painted += rows as u64 * width as u64 * 4;
        row += rows;
    }
    shared::release(run);
    let micros = crate::time::tsc_micros_since(started);
    let mut server = SERVER.lock();
    server.paints = server.paints.saturating_add(1);
    server.paint_micros = server.paint_micros.saturating_add(micros);
    server.paint_bytes = server.paint_bytes.saturating_add(painted);
    true
}
