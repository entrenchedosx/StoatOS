# TigerUI and graphical ABI v1

TigerOS 0.2 uses a native userspace drawing library and a process-owned window
protocol. `tiger-protocol` defines the allocation-free wire types; `tiger-rt`
owns syscall wrappers and the userspace allocator; `tiger-ui` owns client pixel
surfaces, event decoding, drawing primitives and reusable controls. Applications
compile as ordinary standalone Rust ELF files for `x86_64-unknown-none`.

The shell still owns window decoration, stacking, focus, taskbar and screen
composition. A client owns its editor, file list or terminal state and paints its
client area in Ring 3. The same pure Rust theme, widget, icon, wallpaper and
cursor source files compile into shell and client binaries, so moving execution
out of the kernel does not introduce a second divergent visual implementation.
These source inclusions are a transitional source layout, not calls into Ring 0.

## Compatibility and representation

The original syscall ABI calls 0–15 and `VERSION == 1` are preserved. Graphical
protocol version `tiger_protocol::GUI_VERSION == 1` adds calls 16–23 and 39; the settings and process-message calls 40–42 were added later without changing any v1 layout. It uses
the existing `int 0x80` entry: operation in RAX, arguments in RDI, RSI, RDX and
R10, signed result in RAX. Negative results are errors, including `-22` invalid
arguments, `-14` inaccessible user memory and `-38` unsupported operation.
Applications should use `tiger-rt`, rather than copying these numbers.

All wire fields are fixed-width integers or fixed byte arrays in `repr(C)`
structures; none contain Rust enums, references, booleans or uninitialized
padding. Layout sizes are checked at compile time. x86-64 is little endian.
Reserved flags and fields must be zero. A future incompatible layout requires
a new protocol version or syscall; silently changing a v1 layout is prohibited.

| Call | Arguments | Result |
| --- | --- | --- |
| 16 WINDOW_CREATE | CreateSpec pointer, size=112 | process-owned window handle |
| 17 WINDOW_DESTROY | handle | 0 |
| 18 WINDOW_PRESENT | handle, PresentSpec pointer, size=40 | 0 |
| 19 WINDOW_EVENT | handle, writable Event pointer, size=32 | 1 event, 0 empty |
| 20 WINDOW_TITLE | handle, UTF-8 pointer, byte length | 0 |
| 21 CLIP_SET | UTF-8 pointer, byte length | 0 |
| 22 CLIP_GET | writable buffer, byte capacity | bytes copied |
| 23 GUI_WAIT | handle, timeout in milliseconds | 0 after wake/timeout |
| 39 WINDOW_CANCEL_CLOSE | handle | cancel the shell's pending close deadline |

Window handles belong to the calling process. Every operation validates PID
ownership in the kernel. A handle is neither a kernel pointer nor permission to
map a surface. The kernel drops window resources when their owner exits, is
killed, or faults. Clients should also destroy windows on orderly shutdown.

`CreateSpec` contains `width`, `height`, `kind`, `flags` (four u32 fields), then
96 title bytes. The title is UTF-8 terminated by zero with zeroed trailing bytes;
the longest title is 95 bytes. TigerUI truncates display titles at a valid UTF-8
boundary so long filenames remain openable; the raw protocol rejects malformed
or overlong titles. Client areas are bounded to 64–1920 pixels wide
and 64–1080 pixels high, with at most four windows per process. `kind` is the
application identity: Terminal 0, Files 1, Notes 2, Settings 3, About 4,
Processes 5. It does not change handle ownership or memory permissions.

## Surfaces and damage

Clients allocate private ARGB8888 row-major pixel buffers. A pixel is a u32
`0xAARRGGBB`; source stride is measured in pixels. There is no shared framebuffer
mapping and no client access to compositor or arbitrary physical memory.

`PresentSpec` is six u32 fields (`x,y,w,h,stride,format`), followed by u64
`pixels` and `byte_len`. Format 1 is ARGB8888. The destination is the client-area
rectangle; the source pointer addresses that rectangle's first pixel. The
kernel validates nonzero extents, checked destination bounds, `stride >= w`,
format, accessible source pages and the source byte span
`((h - 1) * stride + w) * 4`. The span and supplied byte length must both fit
within 256 KiB. The kernel copies the validated source into its own surface.
No caller-owned pointer survives syscall return.

`Window::present_damage` clips damage and splits it into bounded row tiles.
Stride gaps count toward each transfer limit. A full 1920×1080 surface therefore
uses multiple calls, instead of holding a kernel critical section for an
unbounded eight-megabyte copy. Each tile is independently visible; v1 does not
promise atomic whole-frame presentation. Applications can request a full
`present()` after resize or redraw only changed regions between input events.
This is software rendering, not GPU acceleration.

## Input and lifetime events

`Event` is 32 bytes: `kind:u32, flags:u32, a:i32, b:i32, c:i32, d:i32,
text:u32, reserved:u32`. `reserved` is zero. Pointer coordinates are relative
to the client area, and may be negative while dragging outside it.

| Kind | Meaning |
| --- | --- |
| 1 KEY | `a` physical Key discriminant; flags bit 0 pressed, bit 1 repeat; `b` modifier mask; `text` Unicode scalar or zero |
| 2 POINTER | `a=x,b=y,c=subtype,d=held button mask`; subtype 0 move, 1 down, 2 up, 3 scroll |
| 3 FOCUS | `a=1` focused, `a=0` unfocused |
| 4 RESIZE | `a=width,b=height`; recreate private surface and repaint |
| 5 CLOSE | shell requests client close |
| 6 POINTER_LEFT | clear hover state |
| 7 OVERFLOW | `a` dropped-event count; invalidate transient input state/repaint |
| 8 SETTINGS | `a` revision of the desktop settings now in force; re-read them with SETTINGS_GET. Ignore it if this process has submitted a newer revision |

Modifier bits are Shift=1, Ctrl=2, Alt=4, Meta=8, Caps Lock=16, Num Lock=32.
Pointer button bits are Left=1, Right=2, Middle=4. For down/up, `flags` is the
single changed button's bit. For scroll, it is the signed wheel notch count
encoded as u32, positive upwards. For move, flags is zero. The button mask is
the state after the event. Key decoding uses an explicit bounded key table;
unknown values and invalid Unicode never become invalid Rust enum values.

Poll events until the queue is empty, handle close/focus/resize explicitly,
then wait with a bounded timeout for the application's next tick. Waiting is
a scheduling primitive, not a busy poll. Queue overflow is observable through
the overflow event; v1 has no delivery guarantee for every pointer motion.
The clipboard is a shared UTF-8 service, bounded to 64 KiB; it is not a file or
a direct cross-process memory mapping.

A shell close request starts a bounded unresponsive-client deadline. A client
that needs a Save/Discard/Cancel dialog calls `Window::cancel_close()` (call 39)
before displaying it. Closing after Save/Discard exits normally; Cancel keeps
the application running. Ignoring close without cancelling may be terminated
by the shell, so a crashed client cannot leave an immortal window.

## TigerUI application interface

```rust,ignore
use tiger_ui::{Window, UiEvent};

let mut window = Window::create("Example", 640, 440, 2)?;
loop {
    while let Some(event) = window.poll_event()? {
        match event {
            UiEvent::Close => return Ok(()),
            UiEvent::Resized(size) => window.resize_surface(size)?,
            _ => { /* update application-owned state */ }
        }
    }
    let mut canvas = window.surface_mut().canvas();
    // Paint labels/buttons/editor using the normal tiger-gfx Canvas.
    drop(canvas);
    window.present()?;
    window.wait(100)?;
}
```

Public modules include:

* `ui::theme`: palette, accents and bundled proportional/monospaced fonts.
* `ui::widgets`: buttons, icon buttons, text inputs, scrollbars, toggles and chips.
* `ui::icons`, `ui::cursor`, `ui::wallpaper`: shared native visual primitives.
* `controls`: labels, UTF-8-safe single-line field model, scroll/visible-row
  state, list/menu row rendering and toolbar/content/footer layout.

Controls are deliberately small: applications keep their own model, selection,
hit rectangles and focus state. The existing full Notes editor is reused in the
userspace app adapter, rather than being replaced by the single-line field.

The runtime provides a userspace global allocator only on the freestanding
target. Small objects reuse bounded 1 MiB first-fit arenas; large surface buffers
use individually owned page ranges and are freed on drop. At most 24 arenas are
retained per process; address-space cleanup reclaims them on exit. The ABI
allows up to 4096 pages per explicit allocation and a bounded per-process heap.
Window creation/resizing uses `Surface::try_new` and returns an allocation error
without replacing the previous surface on resize failure. Ordinary Rust
`Vec` allocation failure terminates the client, so it must remain contained by
process fault/exit cleanup. There are no userspace threads in this ABI.

## Filesystem and process extensions

Calls 24–38 supply directory listing, metadata, mkdir, process listing/kill,
stdin delivery, application launch/arguments, power, system information, range
I/O, truncation, rename and sync; calls 40–42 supply desktop settings and the
text records of `GUI_TEXT` processes. [ABI.md](ABI.md) lists every call, its
capability requirement and the filesystem write policy.
`DirRecord` is 272 bytes (`kind:u32,name_len:u32,size:u64,name:[u8;256]`);
the raw directory syscall uses byte capacity and returns byte length, while the
typed runtime wrapper accepts/returns record counts. `FileInfo` is 40 bytes
(`size:u64,kind:u32,read_only:u32,persistent:u32,reserved:u32,capacity:u64,used:u64`).
File kind 0 means regular file, 1 means directory.

`FileIo` is six u64 fields (`path,path_len,offset,buffer,length,flags`) and is
48 bytes. Read/write-at requests are limited to 64 KiB and flags zero; larger
files use multiple bounded calls. Sync success reflects the storage driver's
implemented flushing behavior, not an untested power-loss guarantee.

## TigerUI controls

`tiger-ui` supplies the window wrapper and portable control models that every
application shares. They only map events to state; applications keep their data
and layout, and painting reuses the same widget code as the desktop shell.

| Control | Model |
| --- | --- |
| `Window` | private surface, bounded damage tiles, event polling, title and close handshake |
| `TextField` | UTF-8-safe single-line editing and caret |
| `Button` | hover/press/click: a click needs press and release inside; disabled state |
| `ListView` | selection, hover, wheel and keyboard navigation, double-click, scroll clamping, hit testing against a scrolled viewport |
| `ContextMenu` | popup kept inside a bounding rectangle (flips at edges), disabled entries, separators, keyboard navigation |
| `Scroll`, `Layout`, `list_row`, `menu_item` | scrolling arithmetic and shared row/menu painters |

Tiger Processes is built from `ListView`, `Button` and `TextField`. Notes, Files,
Terminal, Settings and About share their painting code with the kernel-hosted
compatibility versions, so there is one implementation of each application.
`ContextMenu` has host tests but no application uses it yet.

## Validation boundaries

`cargo test -p tiger-protocol -p tiger-ui -p tiger-rt` covers exact wire layouts,
title/dimension limits, all key values/modifier combinations, malformed key and
pointer events, surface overflow/stride/length rejection, full-HD tile coverage,
narrow-damage stride accounting, UTF-8 field editing and layout/scroll bounds.
`cargo check -p tiger-rt -p tiger-ui --target x86_64-unknown-none` verifies that
the runtime allocator and toolkit compile for the real userspace target.

These host checks do not by themselves establish GUI isolation, focus,
preemption, clipboard behavior or crash recovery. See `VALIDATION.md` and the
captured QEMU integration results for the actually exercised end-to-end paths.

## Shared-memory surfaces (syscalls 43-45)

A client asks for shared buffers with `SURFACE_MAP`; the copying protocol above
stays available as the fallback and is what a window uses if the map is refused
(no contiguous run of that size, or the surface budget is spent).

* **Layout.** One physically contiguous, zeroed run holds two equal buffers of
  `stride x height` ARGB pixels, mapped user read/write and never executable at
  `0x4000_0000 + slot * 16 MiB` (a slot per window, eight per process). The reply
  (`SurfaceInfo`: address, width, height, stride, buffers, back index, buffer
  bytes) is checked for consistency by the runtime before any pixel is touched.
* **Frame protocol.** The compositor reads only the *front* buffer; the client
  draws only into the *back* buffer. `SURFACE_PRESENT {buffer, flags, x, y, w, h}`
  must name the back buffer and a non-empty rectangle inside the window (every sum
  is overflow-checked); the kernel makes it the front buffer, records the damage
  and returns the new back index. Unless the client passes `PRESENT_FULL_REDRAW`,
  the damaged rectangle is first copied into the buffer being retired, so the back
  buffer always holds the last frame and incremental drawing works.
* **Tearing.** The compositor copies the front buffer in 32-row bands, taking the
  window-server lock for each band. A flip between bands restarts the walk (at
  most three times; after that the frame is finished from whatever is front and the
  window is repainted next frame), so a composed frame does not mix two presented
  frames. On one CPU the client cannot run while a band is copied. A client that
  writes the buffer it has already presented can tear only its own window.
  Copied pixels are forced opaque, as in the copying path.
* **Resize.** The desktop gives the window a new run (the overlapping area of the
  old front buffer is carried over). The client's old mapping stays valid, because
  its own reference keeps the frames alive; presents against it return `2` and are
  ignored. The resize event makes the runtime map again, which replaces the old
  mapping.
* **Lifetime.** The window server and each mapping hold references to the run; the
  frames return to the allocator when the last one is released: on
  `WINDOW_DESTROY`, when the desktop closes the window, when the process exits or is
  killed, and after a crash. Frames are zeroed when allocated, so a new surface
  never shows what the frames held before.
* **Budget.** A shared surface counts twice (two buffers) against the 32 MiB
  surface budget; a refused map changes nothing and the window keeps copying.

Other system calls never accept a pointer into a mapped surface (`-14`): the
kernel does not treat the mapping as ordinary user memory.

`/sys/gui` reports `presents`, `presents_shared`, `present_copy_bytes`,
`present_sync_bytes`, `compose_paints`, `compose_us`, `compose_bytes`,
`shared_windows`, `shared_runs`, `shared_kib`, `shared_peak_kib` and, per window,
`backing=shared|copy`.
