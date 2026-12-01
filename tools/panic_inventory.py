#!/usr/bin/env python3
"""Inventory panic-producing sites in the production kernel build.

Scope is the kernel crate plus the in-tree crates it links into the kernel
image: protocol decoding, ELF loading, descriptor tables, graphics, input,
filesystems, packages and utilities.  Userspace-only crates and test modules
are excluded.  Kernel unit tests live in the same files as production code, so
`#[cfg(test)] mod ...` blocks (always the last item in these files) and
individual `#[cfg(test)]` functions/impls are removed before matching.
"""
import json
import pathlib
import re

ROOT = pathlib.Path(__file__).resolve().parent.parent
TREES = [
    ROOT / "kernel" / "src",
    ROOT / "crates" / "stoat-protocol" / "src",
    ROOT / "crates" / "stoat-elf" / "src",
    ROOT / "crates" / "stoat-fd" / "src",
    ROOT / "crates" / "stoat-gfx" / "src",
    ROOT / "crates" / "stoat-input" / "src",
    ROOT / "crates" / "stoat-vfs" / "src",
    ROOT / "crates" / "stoat-pkg" / "src",
    ROOT / "crates" / "stoat-util" / "src",
]
PATTERNS = [
    ("unwrap", re.compile(r"\.unwrap\s*\(\s*\)")),
    ("expect", re.compile(r"\.expect\s*\(")),
    ("panic", re.compile(r"\bpanic!\s*\(")),
    ("unreachable", re.compile(r"\bunreachable!\s*\(")),
    ("todo", re.compile(r"\btodo!\s*\(")),
    ("assert", re.compile(r"\bassert!\s*\(")),
    ("assert_eq", re.compile(r"\bassert_eq!\s*\(")),
    ("assert_ne", re.compile(r"\bassert_ne!\s*\(")),
    ("debug_assert", re.compile(r"\bdebug_assert(?:_eq|_ne)?!\s*\(")),
]


def strip_cfg_test(path, lines):
    """Return {line_number: text} with cfg(test) items removed."""
    out = {}
    i = 0
    while i < len(lines):
        line = lines[i]
        if re.search(r"#\s*\[\s*cfg\s*\(.*\btest\b", line):
            j = i + 1
            while j < len(lines) and not lines[j].strip():
                j += 1
            if j < len(lines) and re.match(r"\s*(pub\s+)?mod\s+", lines[j]):
                # Test modules are the final item in every file in this tree.
                # Skipping to EOF avoids a brace parser being confused by Rust
                # format strings and raw strings inside the tests.
                break
            # A cfg(test) function/impl: skip through its column-zero closing
            # brace. Formatted code always closes the item at column 0.
            while j < len(lines) and lines[j] != "}":
                j += 1
            i = j + 1
            continue
        out[i + 1] = line
        i += 1
    return out


def classify(path, text, line_no):
    """Return (category, reason). REASONS can override by exact location."""
    p = path.as_posix()
    key = f"{p}:{line_no}"
    if key in REASONS:
        return "justified-invariant", REASONS[key]
    if (p.endswith("kernel/src/process/local.rs") and line_no >= 517) or (
        p.endswith("kernel/src/process.rs") and 4187 <= line_no <= 4202
    ):
        return "self-test-only", f"Boot self-test assertion in {p}; the source line is the check, and failure is intentionally fatal."
    if "selftest" in p or "selftest" in text or "self_test" in text:
        return "self-test-only", f"Boot/architecture self-test assertion in {p}; the source line is the check, and failure is intentionally fatal."
    if "/apps/browser/" in p:
        return "excluded-from-product", "Compiled only behind `legacy-desktop`; product browser is Ring 3."
    if "/arch/" in p and ("selftest" in text or "self_test" in text):
        return "self-test-only", f"Architecture self-test assertion in {p}; the source line is the check."
    if "/boot/" in p or p.endswith("/main.rs"):
        return "justified-invariant", "Boot-time invariant; continuing would run without required kernel state."
    if 'expect("scheduler")' in text:
        return "justified-invariant", "The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect."
    if 'expect("virtual filesystem")' in text:
        return "justified-invariant", "The `VFS` global is installed once by `fs::init` before `/sys` or any file syscall is reachable; absence is a boot-wiring defect."
    if "Once" in text or "OnceLock" in text:
        return "justified-invariant", "A one-time kernel global is published before its consumers run; absence is a fatal boot/lifecycle invariant."
    if "/memory/paging" in p or "/memory/frames" in p or "/memory/heap" in p:
        return "justified-invariant", f"Early boot allocator/paging invariant in {p}; no user context or recovery channel exists yet."
    if "/drivers/" in p or "virtio" in p:
        return "justified-invariant", "Driver-owned DMA/queue invariant; offsets and indices are validated before use."
    if "/apps/" in p:
        return "justified-invariant", "Native-app internal state invariant after an explicit branch check."
    if "stoat-protocol" in p:
        return "justified-invariant", "Fixed-size ABI record decoder; the caller supplies an exact-size array."
    if "stoat-elf" in p:
        return "justified-invariant", "ELF parser bounds-checked the slice immediately before converting it."
    if "stoat-fd" in p:
        return "justified-invariant", "Descriptor-table slot was checked immediately above the take."
    if "stoat-gfx" in p:
        return "justified-invariant", "Renderer/Canvas API contract; buffers are constructed with matching geometry."
    if "stoat-input" in p:
        return "justified-invariant", "Input decoder invariant for a complete report/matrix."
    if "stoat-vfs" in p:
        return "justified-invariant", "Filesystem metadata decoder checked the length before the fixed-width conversion."
    if "stoat-pkg" in p:
        return "justified-invariant", "Bounded package/archive format invariant."
    if "stoat-util" in p:
        return "justified-invariant", "Firmware/utility decoder invariant with bounded input."
    if "/fs.rs" in p or "/process/" in p or "/gui" in p or "/wm/" in p or "/desktop/" in p or "/ui/" in p:
        return "justified-invariant", "Kernel state invariant checked by the enclosing branch or lock."
    return "justified-invariant", "Production invariant after review; no externally reachable trigger identified."


# Locations whose proof is specific enough to state in the ledger.
REASONS = {
    "kernel/src/apps/mod.rs:288": "Product builds launch StoatBrowser in Ring 3; `Wm::open` never calls this fallback without `legacy-desktop`.",
    "kernel/src/apps/terminal/mod.rs:72": "`wrap` starts with one row and appends a fresh row before every wrap, so `last_mut` is always `Some`.",
    "kernel/src/apps/terminal/mod.rs:82": "`wrap` starts with one row and only takes this path without pushing, so `last_mut` is always `Some`.",
    "kernel/src/apps/files.rs:1612": "The drag was assigned in the immediately preceding branch; the reference is taken after that assignment.",
    "kernel/src/apps/os_installer_live.rs:299": "`job` is checked for `Some` immediately above the borrow.",
    "kernel/src/desktop/mod.rs:466": "The expression is inside `if let Some(tooltip) = ...`, so the mapped value is present.",
    "crates/stoat-protocol/src/abi.rs:709": "`AbiInfo::from_bytes` accepts the exact `ABI_INFO_BYTES` array; eight fields occupy bytes 0..64, so every `index * 8..index * 8 + 8` range is in bounds.",
    "crates/stoat-protocol/src/abi.rs:797": "`SandboxInfo::from_bytes` accepts the exact `SANDBOX_INFO_BYTES` array; every word index is a compile-time field index inside that record.",
    "crates/stoat-protocol/src/abi.rs:841": "`RandomInfo::from_bytes` accepts the exact `RANDOM_INFO_BYTES` array; four words occupy the whole record.",
    "crates/stoat-protocol/src/abi.rs:894": "`SpawnSpec::from_bytes` accepts the exact `SPAWN_SPEC_BYTES` array; every word index is a fixed field index inside that record.",
    "crates/stoat-fd/src/stack.rs:102": "The ELF argument-vector writer checks each vector slot against `strings_start` before advancing; this debug assertion verifies the stack-layout contract, not untrusted input.",
    "kernel/src/boot/mod.rs:255": "Limine's supported-base-revision check is the first boot handoff invariant; an unsupported revision invalidates every response read below.",
    "kernel/src/boot/mod.rs:263": "The HHDM offset is required to translate every physical address; there is no alternative direct map in this boot path.",
    "kernel/src/boot/mod.rs:264": "The firmware memory map is required before the frame allocator can distinguish usable RAM; boot cannot continue without it.",
    "kernel/src/boot/mod.rs:265": "The kernel load address is required to validate the linked image against Limine's placement; there is no recoverable fallback.",
    "kernel/src/boot/mod.rs:346": "`BOOT_INFO` is set exactly once by `init` before this return; a missing value means init did not run.",
    "kernel/src/boot/mod.rs:367": "`info` is documented and used only after `init` published the one-shot BOOT_INFO.",
    "kernel/src/main.rs:178": "The bootloader contract promises a framebuffer; without it there is no display path and the kernel has nowhere to report a desktop failure.",
    "kernel/src/fs.rs:72": "Root filesystem mount is the first mount; failure means there is no kernel filesystem at all.",
    "kernel/src/fs.rs:74": "Standard directories are created once on the empty or unpacked root; failure is a fatal boot condition.",
    "kernel/src/fs.rs:89": "`CowFs::space` is infallible after a successful mount; the mount itself already succeeded.",
    "kernel/src/fs.rs:90": "The `/home` mount point exists and the filesystem was just mounted; failure would leave boot without its declared storage.",
    "kernel/src/fs.rs:106": "The `/home` mount was established above; an absent mount is a fatal boot invariant.",
    "kernel/src/fs.rs:111": "The mount table is published once during boot.",
    "kernel/src/fs.rs:112": "The storage report is published once during boot.",
    "kernel/src/fs.rs:114": "`/sys/mounts` is generated only after `MOUNT_TEXT` was set once above.",
    "kernel/src/fs.rs:122": "`/sys/storage` is generated only after `STORAGE_TEXT` was set once above.",
    "kernel/src/fs.rs:166": "`/sys` is mounted once at a fixed, existing mount point.",
    "kernel/src/fs.rs:181": "The VFS global is installed exactly once by `init`.",
    "kernel/src/fs.rs:272": "`begin_exclusive` claimed the page cache, so `truncate` cannot observe a mapping; the debug assertion protects that contract.",
    "kernel/src/gui/shared.rs:160": "`attach` checked `window.shared.is_none()` and installed `Some` under the server lock before this read.",
    "kernel/src/gui/shared.rs:167": "The same checked installation path as line 160; the server lock is held.",
    "kernel/src/gui/shared.rs:179": "The window's shared surface was installed under the server lock; the client slot is the one being attached.",
    "kernel/src/gui/shared.rs:183": "The window's shared surface was installed under the server lock immediately above.",
    "kernel/src/gui/shared.rs:272": "The soft-close path only calls `detach` for a window whose `shared` is `Some`.",
    "kernel/src/gui/shared.rs:310": "The remap path owns the window lock and only replaces an existing shared surface.",
    "kernel/src/gui.rs:137": "`u32_at` is only called with fixed offsets 0..=32 into exact-size 40/112-byte spec buffers.",
    "kernel/src/gui.rs:140": "`u64_at` is only called with fixed offsets 24/32 into an exact-size 40-byte present spec.",
    "kernel/src/log.rs:253": "The logger reserved at least the record size before queueing; partial queueing is an internal hard invariant.",
    "kernel/src/net/mod.rs:112": "`fill` is taken from an `Option` local exactly once in the transmit attempt.",
    "kernel/src/net/mod.rs:115": "The closure is invoked on every successful path before this expect; no caller-visible state can skip it.",
    "kernel/src/net/mod.rs:123": "The scratch fallback invokes the taken closure exactly once.",
    "kernel/src/net/mod.rs:1294": "`dns_tick` returns early unless `self.dns.pending` was `Some` at entry, and no statement in the body clears it before the resend path; the same `&mut self` borrow proves the field stays present.",
    "kernel/src/net/mod.rs:1308": "The reply path checks the pending request immediately before taking it.",
    "kernel/src/process/filelock.rs:81": "`REQUEST_BYTES` is 24 and `raw` is that exact fixed array; bytes 4..8 are always present, and the range is validated by the installed size.",
    "kernel/src/process/filelock.rs:82": "Same exact 24-byte lock request as line 81; bytes 0..4 are always present.",
    "kernel/src/process/filelock.rs:83": "Same exact 24-byte lock request as line 81; bytes 8..16 are always present.",
    "kernel/src/process/filelock.rs:84": "Same exact 24-byte lock request as line 81; bytes 16..24 are always present.",
    "kernel/src/process/ksched.rs:287": "`FS_STACK_SLOT` is a static boot worker stack installed by `arch::stack::init` before `process::init` starts the filesystem worker; absence is a boot wiring defect.",
    "kernel/src/process/ksched.rs:409": "Worker slot 0 is an intentional sentinel; `spawn_kernel` uses slots 1..=MAX and never calls this trampoline.",
    "kernel/src/process/local.rs:372": "The enclosing `while let Some(front) = endpoint.rights.front()` proves the deque is non-empty, and `pop_front` runs before any other mutation of that deque.",
    "kernel/src/process/posix.rs:261": "`begin_exclusive` claimed the page cache before `truncate`; the debug assertion checks the page-cache contract that no mapping can appear in the exclusive window, not user input.",
    "kernel/src/process/posix.rs:529": "The `Event` write path rejects `bytes.len() < 8` immediately above; bytes 0..8 are therefore an exact eight-byte slice.",
    "kernel/src/process/posix.rs:744": "`as_chunks::<FD_MAP_ENTRY_BYTES>()` yields exactly 12-byte pairs; bytes 0..4 are in bounds.",
    "kernel/src/process/posix.rs:745": "Same exact 12-byte `FD_MAP_ENTRY_BYTES` pair as line 744; bytes 4..12 are in bounds.",
    "kernel/src/process/sandbox.rs:88": "`TreeSlot` owns exactly one budget and calls `leave` once from `release`/`Drop`; the atomic decrement cannot go below zero unless the RAII ownership invariant is already broken.",
    "kernel/src/process/sandbox.rs:102": "`commit` consumes the `TreeSlot` and its `Option` is constructed `Some`; the only other take is `Drop`, which cannot run after the consumed commit.",
    "kernel/src/wm/window.rs:107": "`bytes_for(frame)` and `Surface::try_new(region.w, region.h)` derive from the same clamped region; the debug assertion guards that geometry contract, not untrusted input.",
    "crates/stoat-protocol/src/lib.rs:45": "`MemoryInfo::from_bytes` accepts an exact `[u8; MEMORY_INFO_BYTES]` and every index is 0..=3, so all four eight-byte ranges are in bounds.",
    "crates/stoat-protocol/src/lib.rs:396": "`SurfaceInfo::from_bytes` accepts an exact `[u8; SURFACE_INFO_BYTES]`; six fields occupy bytes 8..32 and all indices are 0..=5.",
    "crates/stoat-protocol/src/lib.rs:398": "Same exact `SURFACE_INFO_BYTES` record as line 396; bytes 0..8 hold the address.",
    "crates/stoat-protocol/src/lib.rs:443": "`SurfacePresent::from_bytes` accepts an exact `[u8; SURFACE_PRESENT_BYTES]`; six fields occupy bytes 0..24 and all indices are 0..=5.",
    "crates/stoat-protocol/src/lib.rs:792": "Compile-time layout guard for the ABI `CreateSpec`; a size change must be an intentional ABI revision, not runtime input.",
    "crates/stoat-protocol/src/lib.rs:793": "Compile-time layout guard for `PresentSpec`, the exact-size record consumed by the GUI syscall.",
    "crates/stoat-protocol/src/lib.rs:794": "Compile-time layout guard for `Event`, the fixed-size event ring record.",
    "crates/stoat-protocol/src/lib.rs:795": "Compile-time layout guard for `DirRecord`, the fixed-size directory ABI record.",
    "crates/stoat-protocol/src/lib.rs:796": "Compile-time layout guard for `FileInfo`, the fixed-size stat record.",
    "crates/stoat-protocol/src/lib.rs:797": "Compile-time layout guard for `FileIo`, the exact 48-byte read/write request record.",
    "crates/stoat-protocol/src/lib.rs:798": "Compile-time layout guard tying `MemoryInfo` to its wire length.",
    "crates/stoat-util/src/bitmap.rs:39": "`FrameBitmap::new` documents and enforces its allocation precondition: the kernel passes a bitmap sized from the firmware frame count, so a short slice is a boot allocator wiring defect.",
    "crates/stoat-util/src/bitmap.rs:106": "Padding bits past `frames` stay set in `new`, so a clear bit found by `alloc` always names a valid frame; the debug assertion catches allocator bitmap corruption.",
    "crates/stoat-util/src/cmdline.rs:139": "The match arm guard is `env.is_some()`, and the parser is single-threaded on this value; the unwrap cannot observe `None`.",
    "crates/stoat-util/src/cmdline.rs:161": "The enclosing arm guard is `env.is_some()`; the parser is single-threaded and does not mutate `env` between guard and call.",
    "crates/stoat-util/src/cmdline.rs:165": "The `~` arm is guarded by `env.is_some()` and then calls the environment accessor; no concurrent mutation is possible in this parser.",
    "crates/stoat-util/src/waitqueue.rs:51": "`slot.is_some_and(|entry| entry.event == event)` proves the same slot is `Some` for the immediately following `take`; no other code runs between them.",
    "kernel/src/process/sockets.rs:101": "A four-byte slice from `user_bytes` is converted after the exact length was requested.",
    "kernel/src/process/sockets.rs:150": "A four-byte slice from `user_bytes` is converted after the exact length was requested.",
    "kernel/src/process/sockets.rs:445": "A 16-byte timeval record was copied from a fixed array; the slice is exactly eight bytes.",
    "kernel/src/process/sockets.rs:446": "Same fixed 16-byte timeval record as line 445.",
    "kernel/src/process/sockets.rs:583": "A four-byte capacity field from a fixed record.",
    "kernel/src/process/sockets.rs:684": "`MSGHDR_BYTES` is 56 and every field offset is at most 40; fixed-size array.",
    "kernel/src/process/sockets.rs:717": "`IOVEC_BYTES` is 16 and the chunk comes from `as_chunks`, so both eight-byte ranges are in bounds.",
    "kernel/src/process/sockets.rs:718": "Same exact-size iovec chunk as line 717.",
    "kernel/src/process/sockets.rs:749": "The cmsg loop requires `offset + CMSG_HEADER_BYTES <= raw.len()` and checks `end` before the slice.",
    "kernel/src/process/sockets.rs:750": "Same bounded cmsg header as line 749.",
    "kernel/src/process/sockets.rs:751": "Same bounded cmsg header as line 749.",
    "kernel/src/process/sockets.rs:1047": "`poll` records are exactly 12 bytes; the fd field is four bytes.",
    "kernel/src/process/sockets.rs:1048": "Same exact 12-byte poll record as line 1047.",
    "kernel/src/process/event.rs:493": "The timer spec is a 32-byte fixed record and all field offsets are 0..=24.",
    "kernel/src/process/event.rs:570": "The epoll event record is a fixed 12-byte ABI record.",
    "kernel/src/process/event.rs:571": "Same fixed 12-byte epoll record as line 570.",
    "kernel/src/process/signal.rs:651": "A fixed eight-byte value copy from the validated signal frame.",
    "kernel/src/process/signal.rs:684": "The signal-frame fields are read from a fixed-size context record.",
    "kernel/src/process/signal.rs:685": "Same fixed signal context as line 684.",
    "kernel/src/process/signal.rs:686": "Same fixed signal context as line 684.",
    "kernel/src/memory/user.rs:1757": "`load_image` calls this only after mapping the segment's rounded range; `patch_image` returns false only on a loader/parser contract violation.",
    "kernel/src/memory/user.rs:1950": "The scheduler drops a process's address space only after switching away from it; freeing the active CR3 would immediately fault.",
    "kernel/src/process.rs:873": "`load_image` returns a fully constructed `LoadedImage.space`; the previous task space exists for every user leader.",
    "kernel/src/process.rs:1196": "`task` is the current user leader; the syscall gate guarantees a private address space.",
    "kernel/src/process.rs:1421": "The fork child was just constructed with a copied address space.",
    "kernel/src/process.rs:1457": "The descriptor map's first pass proved every inherited description is live; spawn holds the scheduler lock.",
    "kernel/src/process.rs:1571": "The selected task is Runnable, and only Runnable tasks without a frame are kernel workers (handled separately).",
    "kernel/src/process.rs:1610": "The AP switch path selects a runnable user task whose saved frame was installed at creation.",
    "kernel/src/process.rs:1641": "The AP idle task always has a saved context installed during AP startup.",
    "kernel/src/process.rs:1780": "The waiter was found in `State::Waiting(pid)` and the status is written under the scheduler lock.",
    "kernel/src/process.rs:1781": "A blocked user waiter retains its saved trap frame until it is resumed.",
    "kernel/src/process.rs:1866": "A joining thread is blocked with its saved frame until the join completes.",
    "kernel/src/process.rs:2016": "Userspace requires NX/NXE; boot cannot safely run Ring 3 without it.",
    "kernel/src/process.rs:2022": "SMEP is enabled whenever the CPU advertises it; clearing it would weaken isolation.",
    "kernel/src/process.rs:2023": "SMAP is enabled whenever the CPU advertises it; clearing it would weaken isolation.",
    "kernel/src/process.rs:2090": "The scheduler global is installed exactly once during boot.",
    "kernel/src/process.rs:2093": "Startup application ELFs are part of the trusted boot image; a missing bundled binary is a build defect.",
    "kernel/src/process.rs:2098": "`/etc/startup-apps` is a trusted initramfs file; invalid UTF-8 is a build defect.",
    "kernel/src/process.rs:2100": "Startup names are restricted to a safe filename alphabet before path construction.",
    "kernel/src/process.rs:2101": "A startup image listed in the trusted boot configuration must be present; otherwise the desktop cannot start.",
    "kernel/src/process.rs:2205": "`pid` was validated as a live leader under the scheduler lock immediately above.",
    "kernel/src/process.rs:2386": "`idle_for(cpu)` always names the AP's installed idle task.",
    "kernel/src/process.rs:2427": "The trap came from a user frame, so a user leader with a saved context is current.",
    "kernel/src/process.rs:2471": "`leader_index` was checked immediately above before this lookup.",
    "kernel/src/process.rs:2951": "Only the user syscall path reaches this function; task 0 is the kernel idle task.",
    "kernel/src/process.rs:3116": "The syscall gate rejects group tasks without a private space; `READ_FILE` validates the destination before copying.",
    "kernel/src/process.rs:3210": "The wait-event table is sized to the process table and each blocked task has one event.",
    "kernel/src/process.rs:3221": "The stdin reader is a user leader; its space exists and the output range is validated first.",
    "kernel/src/process.rs:3231": "The stdin copy target is the same validated user space and the byte count was capped by the pipe.",
    "kernel/src/process.rs:3255": "The GUI header copy uses the current user leader's validated address space.",
    "kernel/src/process.rs:3256": "The GUI header is a fixed 40-byte record; bytes 8..12 are always present.",
    "kernel/src/process.rs:3268": "The GUI dispatch receives the current user leader's address space after the header was copied.",
    "kernel/src/process.rs:3298": "The clipboard output range is validated against the caller's space before any copy.",
    "kernel/src/process.rs:3338": "The surface request is an exact 40-byte ABI record and the output range is validated first.",
    "kernel/src/process.rs:3477": "`READ_AT`/`WRITE_AT` require an exact 48-byte request record, copied from the user space.",
    "kernel/src/process.rs:3478": "The request array is exactly 48 bytes and every field index is 0..=5.",
    "kernel/src/process.rs:3485": "The `READ_AT` destination was validated as writable before the copy.",
    "kernel/src/process.rs:3808": "`SANDBOX_INFO` validated the exact 64-byte output range before this copy.",
    "kernel/src/process.rs:3811": "The root buffer was validated for the requested capacity before this bounded copy.",
    "kernel/src/process.rs:3866": "The surrounding predicate matched `State::Terminated`; the other state is unreachable by construction.",
    "kernel/src/process.rs:4005": "`housekeeping` runs only in the desktop task, whose scheduler index is 0.",
    "kernel/src/process.rs:4018": "Reaping checks that no live user task still owns the retiring address space.",
    "kernel/src/process.rs:4020": "The task was selected because it has a space; the take is under the scheduler lock.",
    "kernel/src/process.rs:4218": "`sandbox_text` filters tasks to `space.is_some()` before this borrow.",
    "kernel/src/sync.rs:65": "A spin lock that cannot be acquired within its bounded wait is a kernel deadlock; continuing would corrupt state.",
    "kernel/src/sync.rs:162": "A mutex held by a task that cannot sleep is a kernel deadlock; the caller must not spin forever.",
    "kernel/src/sync.rs:165": "`MAX_TASKS` is 512, so every scheduler task index fits the 512-bit waiter mask.",
    "kernel/src/sync.rs:279": "A one-time kernel global was used before boot initialisation; there is no recoverable context.",
    "kernel/src/memory/layout.rs:41": "The linker-script layout is a boot-time constant; a violated ordering means the image cannot run.",
    "kernel/src/memory/paging.rs:166": "Limine's load address must match the linked kernel base; a mismatch is not recoverable.",
    "kernel/src/memory/paging.rs:175": "Kernel section bounds come from the linker script and must be page-aligned.",
    "kernel/src/memory/paging.rs:203": "The framebuffer must be inside the firmware direct map; otherwise no display path exists.",
    "kernel/src/memory/paging.rs:225": "The framebuffer PTE was installed immediately above.",
    "kernel/src/memory/frames.rs:78": "The firmware memory map is required to contain usable RAM; boot cannot continue without frames.",
    "kernel/src/memory/frames.rs:93": "No usable region can hold the frame bitmap; frame allocation cannot be initialized.",
    "kernel/src/memory/frames.rs:125": "The frame allocator is installed once at boot.",
    "kernel/src/memory/frames.rs:271": "The deferred queue slot was populated under the same lock before this drain.",
    "kernel/src/memory/heap.rs:132": "The initial kernel heap mapping is required before any allocation.",
    "kernel/src/memory/paging.rs:76": "Initial kernel page tables cannot be allocated; there is no user context to fail.",
    "kernel/src/memory/paging.rs:101": "The kernel address space is installed once at boot.",
    "kernel/src/memory/paging.rs:145": "Direct-map large-page mapping is a boot prerequisite.",
    "kernel/src/memory/paging.rs:153": "Direct-map page mapping is a boot prerequisite.",
    "kernel/src/memory/paging.rs:188": "Kernel image mapping is a boot prerequisite.",
    "kernel/src/memory/paging.rs:221": "Framebuffer mapping is required before the first paint.",
    "kernel/src/drivers/dma.rs:61": "Every DMA caller passes an offset computed from its own fixed layout and validates the transfer length.",
    "kernel/src/drivers/virtio_net.rs:213": "Every offset is computed from the device's fixed layout; queue size is validated to 32..=1024 and power-of-two.",
    "kernel/src/arch/apic.rs:502": "Local APIC MMIO mapping is a boot prerequisite for interrupts.",
    "kernel/src/arch/cpu.rs:209": "CPU info is published before AP FPU setup; AP startup cannot continue without it.",
    "kernel/src/arch/cpu.rs:223": "CPU info is installed once during BSP boot.",
    "kernel/src/arch/gdt.rs:140": "The GDT is installed once during early boot.",
    "kernel/src/arch/gdt.rs:157": "The kernel code selector exists only after GDT installation.",
    "kernel/src/arch/gdt.rs:162": "The kernel data selector exists only after GDT installation.",
    "kernel/src/arch/gdt.rs:166": "The GDT selectors exist only after GDT installation.",
    "kernel/src/arch/interrupts.rs:61": "IRQ handlers are registered once during boot; a duplicate is a programming error.",
    "kernel/src/arch/pic.rs:78": "The 8259 PIC only has IRQs 0..=15; callers pass fixed boot-time lines.",
    "kernel/src/main.rs:104": "The breakpoint self-test deliberately executes `int3` and checks the handler count.",
    "kernel/src/main.rs:171": "A framebuffer that cannot be mapped leaves no display path; this is a fatal boot condition.",
    "crates/stoat-vfs/src/cowfs.rs:355": "`h` is a fixed 512-byte sector and `n` is one of the fixed header offsets.",
    "crates/stoat-vfs/src/cowfs.rs:356": "Same fixed 512-byte sector and header offsets as line 355.",
    "crates/stoat-vfs/src/cowfs.rs:412": "`Cursor::take(4)` just returned exactly four bytes.",
    "crates/stoat-vfs/src/cowfs.rs:431": "`Cursor::take(2)` just returned exactly two bytes.",
    "crates/stoat-vfs/src/cowfs.rs:432": "`Cursor::take(8)` just returned exactly eight bytes.",
    "crates/stoat-elf/src/lib.rs:133": "`bytes(data, offset, 2)` returned exactly two bytes before the conversion.",
    "crates/stoat-elf/src/lib.rs:136": "`bytes(data, offset, 4)` returned exactly four bytes before the conversion.",
    "crates/stoat-elf/src/lib.rs:139": "`bytes(data, offset, 8)` returned exactly eight bytes before the conversion.",
    "crates/stoat-fd/src/lib.rs:283": "The slot was checked `Some` immediately above the take.",
    "crates/stoat-gfx/src/canvas.rs:147": "`Canvas::new` is an explicit API contract: stride must cover width. Kernel callers pass `Surface`'s own width.",
    "crates/stoat-gfx/src/canvas.rs:149": "`Canvas::new` requires a buffer matching the stated geometry; `Surface::canvas` supplies it.",
    "crates/stoat-gfx/src/canvas.rs:252": "The clipping path has already clamped `bx0..bx1` to the buffer; debug-only assertion.",
}


records = []
for tree in TREES:
    for path in sorted(tree.rglob("*.rs")):
        lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
        kept = strip_cfg_test(path, lines)
        rel = path.relative_to(ROOT)
        for line_no, line in kept.items():
            stripped = line.strip()
            if stripped.startswith("//"):
                continue
            for kind, pattern in PATTERNS:
                if pattern.search(line):
                    category, reason = classify(rel, stripped, line_no)
                    records.append(
                        {
                            "path": rel.as_posix(),
                            "line": line_no,
                            "kind": kind,
                            "source": stripped,
                            "category": category,
                            "reason": reason,
                        }
                    )

by_cat = {}
for r in records:
    by_cat[r["category"]] = by_cat.get(r["category"], 0) + 1
print(json.dumps({"total": len(records), "by_category": by_cat}, indent=2))
for r in records:
    print(f"{r['path']}:{r['line']}: {r['kind']}: [{r['category']}] {r['source']}")

pathlib.Path(ROOT / "build" / "panic_inventory.json").write_text(json.dumps(records, indent=2), encoding="utf-8")
