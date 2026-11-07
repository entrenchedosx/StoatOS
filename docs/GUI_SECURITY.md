# Graphical IPC isolation checks

TigerOS GUI protocol v1 transfers bounded copies of ARGB8888 pixel tiles from
private Ring 3 memory into kernel-owned compositor surfaces. It does not map
compositor memory into clients. Window IDs are monotonically allocated handles;
the server checks the calling PID before changing a window or reading its queue.

The implementation is in `kernel/src/gui.rs`, the wire definitions are in
`crates/tiger-protocol`, and syscall dispatch/identity checks are in
`kernel/src/process.rs`. Unknown handles return `-9` (EBADF), foreign live handles
return `-1` (EPERM), and changing an established application identity returns
`-13` (EACCES). These are handle ownership checks, not user-account permissions.

## Reproducible Ring 3 probes

Build the normal image with `cargo xtask image`, then run this in Tiger Terminal:

```text
run /bin/gui-probe.elf
```

The image must also contain `/bin/gui-probe-child.elf`. Keep at most four other
GUI windows open: the probe intentionally allocates its four-window owner quota
against a global eight-window limit. It removes its temporary `/tmp` marker and
destroys its remaining window before exiting. It is an explicit test executable,
not a startup application.

| Probe | Expected result |
| --- | --- |
| Invalid create dimensions, flags, title encoding/termination/padding, structure size | `-22`, no window published |
| Null, supervisor, noncanonical and overflowing create pointers | `-14` |
| Identity outside the supported kinds, or changing kind after successful create | `-13` |
| Invalid present rectangle, overflow, format, stride, length or pixel alignment | `-22`, no pixels changed |
| Unmapped, supervisor, noncanonical, cross-page and freed pixel buffers | `-14` |
| Invalid event output or read-only output buffer | `-14`; short structure returns `-22` |
| More than four windows owned by one PID | `-28` |
| Child destroys, retitles, paints, dequeues, waits on or cancels close of parent window | `-1` for each call |
| Child waits for a shell focus/resize event after window creation | Event arrives within 1000 ms; reserved fields are zero |
| Child paints its own window, then executes `ud2` | Parent `WAIT` returns `134` |
| Child window after child fault | `-9`; server has reclaimed surface and events |
| Parent window after foreign attacks and child fault | Present/title still succeed |
| Destroyed parent window | Further presentation returns `-9` |

The success line is emitted only after all those assertions pass:

```text
gui isolation probes PASS ownership dimensions pointers crash cleanup
```

The child emits `gui child PASS foreign handles denied; deliberate UD2 follows`
before its intentional fault. QEMU validation must retain the parent success line,
the child's contained exception/exit, the GUI destruction log for its window and
subsequent desktop activity. Source code or a successful build alone is not
evidence that these integration assertions passed.

## Bounds and lock audit

Create and present use the shared wire validators. The kernel then validates the
whole source range against the caller's address space before copying pixels. No
user pointer is stored beyond a syscall. Copies do not rely on unchecked Rust
references to client memory. The transfer bound is 256 KiB; create dimensions are
64..1920 by 64..1080, with four windows per owner, eight globally and a 32 MiB
surface budget. Alpha is forced opaque before compositor storage.

The scheduler may acquire the GUI lock while dispatching a syscall or removing
an exiting owner's windows. GUI event producers release that lock before waking
the scheduler. A failed event copy leaves the event queued. Queue storage is
bounded to 64 entries, motion/resize events coalesce, and overflow produces an
explicit resynchronisation event. `owner_exit` removes surfaces/events
synchronously; the desktop removes the corresponding window-manager adapter at
its next service tick, including adapters for minimised windows.

## Status and limits

| Area | Status | Evidence / limit |
| --- | --- | --- |
| Raw GUI isolation probe source | PARTIAL | Both standalone Rust ELF binaries compile for `x86_64-unknown-none`; QEMU result must be recorded separately |
| Hostile GUI descriptors and pointers | UNTESTED | Assertions above are implemented; pending the current image integration run |
| Cross-process handle denial | UNTESTED | Separate child address space, not a simulated PID |
| Crash cleanup | UNTESTED | Child deliberately faults; parent checks stale handle and continued graphics |
| Event overflow under hostile input | PARTIAL | Bounded server policy inspected; this probe does not inject 64 independent hardware events |
| Shared-memory graphics | NOT IMPLEMENTED | Protocol uses copied tiles; there are no shared surface aliases to validate |
| General kernel allocation failure recovery | PARTIAL | Pixel/event allocations are fallible; incidental string and desktop allocations can still be fatal |
| Multi-user desktop permissions | NOT IMPLEMENTED | Clipboard and filesystem are shared by the single-user session |

The test does not establish full kernel memory safety, denial-of-service
resistance, sustained low-memory stability, or physical-hardware correctness.
