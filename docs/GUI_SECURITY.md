# Graphical IPC isolation checks

StoatOS GUI protocol v1 transfers bounded copies of ARGB8888 pixel tiles from
private Ring 3 memory into kernel-owned compositor surfaces. It does not map
compositor memory into clients. Window IDs are monotonically allocated handles;
the server checks the calling PID before changing a window or reading its queue.

The implementation is in `kernel/src/gui.rs`, the wire definitions are in
`crates/stoat-protocol`, and syscall dispatch/identity checks are in
`kernel/src/process.rs`. Unknown handles return `-9` (EBADF), foreign live handles
return `-1` (EPERM), and changing an established application identity returns
`-13` (EACCES). These are handle ownership checks, not user-account permissions.

## Reproducible Ring 3 probes

Build the normal image with `cargo xtask image`, then run this in Stoat Terminal:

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

## Injected native-window attach failure (test-only)

A window request and its native frame are two different lifetimes. A client can
create a validated surface and die, or the compositor can fail to build the
frame, after which the surface would otherwise sit in the server forever while
the client waits for input that can never arrive. `cargo xtask gui-fault`
exercises exactly that path in QEMU.

The failure is only reachable in a kernel built with the `fault-test-gui-attach`
feature, which is not part of any default or shipped configuration:

* The arm is `Ctrl+Alt+Shift+F10`, handled by the kernel desktop's key path
  before input is routed to any window. Input arrives from the PS/2 driver; no
  syscall, file, window message or environment setting can arm, disarm or
  observe it, so an ordinary application cannot reach the mechanism.
* Arming is one-shot. `WindowManager::open_instance` refuses the next
  attachment exactly as a failed window/surface allocation does, so the real
  cleanup code runs rather than a test-specific shortcut.
* `WindowManager::open_remote` releases the client's surface once when the
  native frame cannot be created. The adapter's `Drop` performs the same
  release, so the explicit path checks ownership first: a handle is never
  destroyed twice.
* The test build also shrinks the destroyed-handle ring from 16 to 2 entries and
  reports `closed_evicted` in `/sys/gui`, making the ring's eviction fallback
  reachable inside one process's four-window quota. Production builds keep the
  larger ring and do not publish the counter.

Three Ring 3 probes run under `cargo xtask gui-fault`:

| Probe | What it establishes |
| --- | --- |
| `/bin/gui-attach-fault.elf` | With the fault armed, the client's next presentation fails with `-9` instead of blocking; the handle leaves `/sys/gui`; the global window count and surface budget return to the pre-request baseline; the one-shot fault is consumed, so a second window from the same process attaches and paints. |
| `/bin/gui-destroy-probe.elf` | A client destroys its handle and keeps executing: the native window closes, focus returns to the remaining window, the taskbar redraws without its entry, and the process then opens and uses another window. The close record precedes the process-exit record. |
| `/bin/gui-stress.elf` (+ `gui-stress-child.elf`) | Create/destroy churn and attach/destroy churn return the quota to baseline every iteration; a four-handle burst overflows the two-entry ring (evictions reported), yet every native window still closes; a child killed while painting is reclaimed; the process opens one more window afterwards. |

All synchronisation is on observable guest state: the probes read `/sys/gui`
counters and wait for their own compositor events, and the host waits for
kernel log records. No check depends on a fixed sleep.

```text
cargo xtask gui-fault            # 47 checks in the recorded run
```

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

## Process authority and notifications

Window handles are only one layer. Process authority is a capability set fixed at
creation (see [ABI.md](ABI.md)): only the Terminal and Processes applications can
end other processes, only the Terminal can power the machine off, only Settings can
change desktop settings, and unprivileged processes cannot write outside `/home`
and `/tmp`. `/home` and `/tmp` are shared, so these rules protect the system
(executables, configuration, desktop state), not one application's files from
another.

Settings travel as text through SETTINGS_SET; the desktop parses, clamps and
applies them, and announces the new revision to every window with event 8. A
client that has submitted a newer revision ignores older announcements.

An exit with any status other than 0 or the explicit kill status 137 while the
process owns a window produces a desktop notification, drawn as a card above the
taskbar (up to four, six seconds each, identical messages folded). Window
surfaces are reclaimed in the same step.

## Status and limits

"Verified" means a passing check in a QEMU integration run (`cargo xtask
smoke02` or `cargo xtask interactions`, TCG, QEMU 11.1, OVMF; evidence in
[VALIDATION.md](VALIDATION.md)).

| Area | Status | Evidence / limit |
| --- | --- | --- |
| Hostile GUI descriptors, pointers, titles, geometry, quotas | WORKING | `gui-probe` passes every assertion above in the smoke02 run |
| Cross-process handle denial | WORKING | the probe's child is a separate address space; all foreign calls return `-1` |
| Crash cleanup (probe child, `cap-test`) | WORKING | surfaces destroyed, stale handles `-9`, desktop keeps running; checked by log and by later input working |
| Native-window attach failure | WORKING | `gui-fault`: a test-only kernel build refuses the next attachment; the surface is released once, the client sees `-9`, quotas return to baseline and the next window attaches |
| Handle destroy without process exit | WORKING | `gui-fault`: window, focus target and taskbar entry disappear while the client keeps running and opens another window |
| Destroyed-handle ring overflow | WORKING | `gui-fault`: 94 evictions in the recorded run; the client-tick fallback closed every native window and no quota leaked |
| Terminate a graphical client during IPC | WORKING | `gui-fault`: child killed while painting; surface reclaimed, no stale window, quotas at baseline |
| Event overflow under input | WORKING | `gui-flood` stops reading, the harness types 80 real events through the PS/2 path; the client sees at most 65 events, an overflow event with a drop count, and its newest keys |
| Capability denial (kill, power, launch, settings, input) | WORKING | `cap-test` from Ring 3; positive paths (own files, own child) also checked |
| System-file write protection incl. `..` spellings | WORKING | `cap-test`; policy function also has host tests |
| Memory, process-table and surface-budget exhaustion | WORKING | `exhaust-test`: 1.25 GiB is reserved lazily, only touched pages are committed, the process table and surface budget fail with errors, resources return, free frames return to within 128 of the start |
| Crash notification toast | WORKING | log line plus a pixel check of the card; screenshot kept |
| Cross-window drag payload isolation | WORKING | the kernel copies and validates the file payload; only the selected destination window can read it, and the destination rechecks the VFS. QEMU covers a move, Ctrl-copy, Escape and a closed-window drag |
| Clipboard lifetime and malformed file metadata | WORKING | bounded 64 KiB kernel copy survives source exit; typed `STOAT-FILES/1` text with traversal, control-character, count and size rejection; stale cut metadata is revalidated and consumed after a complete paste. `stoat-protocol` host tests cover malformed payloads |
| Tooltip and cursor lifetime | PARTIAL | tooltips are shell-owned, clipped and cleared on leave, click, menu, target change and window close; cursor routing covers edges, title, buttons, text, drag targets and Busy. Taskbar/desktop/window-control tooltips are QEMU-verified; the rendered cursor shape has no QEMU assertion |
| Shared-memory graphics | WORKING | `surface-probe` (smoke02): the mapping is user RW and never executable (a child that jumps into it takes a contained page fault); the kernel never accepts a pointer into it (`-14`); the compositor reads only the front buffer, which the client never draws into; frames are freed only after the window and every mapping let go (destroy, desktop close, exit, kill and crash tested, using the kernel's own shared-run and shared-frame counters); foreign and stale handles, wrong-buffer, flag, rectangle-overflow and size attacks are refused. Not tested: a resize racing a present, and the one-CPU argument that a client cannot run during a compositor read does not hold on SMP |
| General kernel allocation failure recovery | PARTIAL | Pixel/event/window allocations are fallible; incidental string and desktop allocations can still be fatal. `exhaust-test` did not trigger such a path |
| Per-user permissions, per-file access control | NOT IMPLEMENTED | One session; every process can read every file and use the shared clipboard |
| Run on WHPX/KVM or physical hardware | UNTESTED | only TCG was available |

These tests do not establish full kernel memory safety, denial-of-service
resistance beyond the listed limits, or physical-hardware behaviour.
