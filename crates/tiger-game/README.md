# TigerOS native game services

`tiger-game` is a `no_std` + `alloc` library for independent Ring 3 applications.
It uses TigerOS syscalls and requires no host operating system in the guest.

| Interface | Behaviour |
| --- | --- |
| `GameWindow::create(title, width, height, kind)` | Native window with two shared ARGB8888 buffers; reports a syscall error if shared allocation fails |
| `GameWindow::frame()` | Exclusive `Frame` with mutable pixels, width, height and stride in pixels |
| `GameWindow::present()` | Flip a fully redrawn frame, skipping the retiring-buffer copy; returns `false` if a resize discarded the frame |
| `GameWindow::present_damage(rect)` | Incremental flip with damage synchronisation; preserves unchanged pixels when switching from full redraw |
| `GameWindow::poll_event()` | Decode native events and remap resized surfaces before returning new dimensions |
| `InputState` | Held keys/buttons and per-frame edges; ignores repeat edges, clears held state on focus loss and overflow |
| `FrameClock` | Monotonic microsecond frame deltas and fixed update steps; capped catch-up retains simulation backlog |
| `time::FramePacer` | Presentation deadlines and rounded-up millisecond GUI wait durations |
| `fs::AssetReader` | Size-limited, seekable asset reads with a 16 KiB read-ahead buffer |
| `fs::read`, `fs::write` | Whole-file convenience functions using bounded transfers and preserving syscall errors |
| `fs::write_replace` | Flush a caller-selected temporary file, rename, flush; temporary file remains on failure |
| `fs::directory_page` | Directory traversal without requiring the complete directory to fit one syscall |
| `thread`, `sync` | Native thread and futex-backed synchronisation APIs re-exported from `tiger-rt` |

Clear per-frame edges with `InputState::begin_frame()` before polling events.
Call `handle` for each event, then perform `FrameClock`'s pending fixed updates.
Draw only into the `Frame` borrow, end that borrow, and call `present`.
After a failed stale presentation, redraw using the dimensions now returned by
`size()`. The maximum native client size is defined by `tiger-protocol`.

Mouse deltas are differences between delivered client coordinates. There is no
pointer capture, raw relative motion, hardware event timestamp or fullscreen API.
This library supplies neither Rust `std`, GPU acceleration, audio nor networking.
File reads observe live files rather than snapshots. Save replacement does not
establish filesystem power-loss consistency. Filesystem mutation policy and
thread/memory quotas remain enforced by the kernel.

Portable logic is covered by `cargo test -p tiger-game`; these host tests never
invoke a TigerOS syscall. Native execution must be verified separately in QEMU.
