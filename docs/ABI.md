# TigerOS userspace ABI v1

TigerOS native programs are separate, statically linked x86-64 ELF64 `ET_EXEC`
files. They execute in Ring 3 with a private lower-half address space. The
`tiger-rt` crate supplies the Rust entry macro, panic handler, and safe wrappers;
applications do not link kernel code or receive kernel pointers.

## Calling convention

The v1 entry mechanism is a DPL3 interrupt gate at vector `0x80`, using
`int 0x80` and `iretq`. An interrupt gate is intentional: the processor changes
to the TSS kernel stack, saves user flags/segments/stack, and clears IF before
the kernel examines arguments. This avoids `sysret` canonical-address hazards
and does not require userspace to configure `GS`. There is no GS-relative CPU
state, so this ABI does not need `swapgs`.

Pass the syscall number in `rax`; arguments go in `rdi`, `rsi`, `rdx`, `r10`.
The return is a signed 64-bit value in `rax`: nonnegative success or a negative
error. Other general-purpose registers are preserved. The compiler must treat
the trap as a memory barrier. No syscall accepts a host-native Rust reference,
trait object, `String` layout, or null-terminated string across the boundary.
Paths/text are UTF-8 pointer/byte-length pairs, and buffers are pointer/length
pairs. User memory permissions must be checked for every page of the complete
range before copying. Scalar arithmetic and canonical address checks precede
page-table walks. Supervisor mappings are never acceptable user buffers.

| Number | Operation | Arguments | Success |
| --- | --- | --- | --- |
| 0 | VERSION | none | `1` |
| 1 | WRITE | UTF-8 pointer, length | bytes sent to stdout |
| 2 | EXIT | exit code (low 8 bits) | does not return |
| 3 | SLEEP | milliseconds | `0` after wake-up |
| 4 | TIME | none | monotonic uptime in milliseconds |
| 5 | GETPID | none | calling process ID |
| 6 | READ_FILE | path pointer, path length, output pointer, capacity | bytes copied |
| 7 | WRITE_FILE | path pointer, path length, input pointer, length | bytes written; replaces file contents |
| 8 | REMOVE | path pointer, path length | `0` |
| 9 | SPAWN | executable path pointer, path length | new PID |
| 10 | ALLOC | number of 4096-byte pages (1–256) | page-aligned, zero-filled private address |
| 11 | GUI_TEXT | UTF-8 pointer, length (at most 1024 bytes) | bytes accepted; updates this process's graphical status |
| 12 | YIELD | none | `0` after rescheduling |
| 13 | WAIT | child PID | child exit status after termination; faults return 128 + exception vector |
| 14 | READ_INPUT | output pointer, capacity | bytes copied or `-11` when no input is available |
| 15 | FREE | allocation base, page count | `0`; releases a complete allocation |

Errors use negative conventional values: `-2` absent process/file, `-11` retry,
`-12` allocation failure, `-14` invalid user memory, `-22` invalid argument,
`-38` unknown syscall. Filesystem and process operations may report additional
documented errors in future ABI-compatible extensions. Programs should handle
all negative values. Syscall 14 is an initial input endpoint, not a POSIX tty;
readiness and routing limitations are listed in STATUS.md.

READ_FILE requires capacity for the entire file and returns `-22` if the output
is too small. The kernel validates writable output pages before copying.
Relative paths resolve from `/home/tiger`. WAIT accepts the caller's own
children, and reports `-2` for an unrelated or absent PID. Normal EXIT status is
the low eight bits; supervisor page faults produce status 142, and externally
killed processes produce status 137. FREE requires an exact allocation base
and page count; partial frees and repeated frees return `-22`.

File buffers and stdout are limited to 64 KiB per call; paths are at most 255
bytes. Standard input is a 256-byte, nonblocking per-process queue fed through
the desktop/terminal. It has no tty line discipline. `tiger-status` consumes
queued text and publishes it through GUI_TEXT. The terminal's `send PID TEXT`
command provides a convenient way to exercise this route.

`GUI_TEXT` is the first explicit graphical IPC operation. It copies text into a
kernel-owned, per-process status record consumed by a desktop window. The
application owns its scheduling and text generation; the kernel owns drawing
and input dispatch. Existing Notes/Files/Terminal remain kernel components
during this incremental migration. This is a bounded text protocol, not shared
framebuffer access or a complete window server protocol.

## Executable and memory contract

The loader accepts little-endian x86-64 ELF64 version 1, System V ABI,
`ET_EXEC`, with at most 32 program headers. Dynamic loaders, relocations,
`PT_INTERP`, `PT_DYNAMIC`, and executable stacks are unsupported. Each loadable
segment starts on a 4096-byte boundary with congruent file offset, is readable,
and cannot be writable and executable simultaneously. Segment page ranges may
not overlap. The entry address must be inside an executable LOAD segment.

Executable segments occupy `0x00400000..0x40000000`; their total rounded memory
size is limited to 16 MiB. Bytes between file size and memory size are zeroed.
The kernel supplies private stack/heap regions outside the image range and
retains ownership of page tables and all higher-half mappings. Applications
must not set IOPL, interrupt flags directly, or access devices. A userspace
exception terminates the offending process, while kernel exceptions retain the
existing fatal diagnostics.

Only `int 0x80` is enabled. Fast `SYSCALL` and `SYSENTER` entry routes are
disabled rather than leaving bootloader-programmed privileged entry points
available to Ring 3. A direct `SYSCALL` instruction therefore causes a contained
invalid-opcode exception. NX support is required for user address spaces.

The freestanding `x86_64-unknown-none` target uses no red zone. The scheduler
saves/restores legacy x87/MMX/XMM state using FXSAVE/FXRSTOR, while AVX and XSAVE
remain disabled. Programs must follow that target contract and must not enable
AVX/extended-vector compiler features.

## Building applications

`cargo xtask image` builds the userspace package before packaging `/bin/*.elf`
into the initramfs. Build applications independently with:

```powershell
cargo xtask users
cargo xtask users --release
```

The userspace build script installs
`userspace/linker.ld`, which links text at `0x400000` and separates RX, R, and RW
LOAD segments. The userspace code model override is required because the
workspace's default target flags use the higher-half kernel code model.
xtask scopes these overrides to its child process and disables userspace release
LTO because the precompiled core library uses a different code model. Kernel
release LTO remains enabled. Direct external builds must use equivalent scoped
flags and the userspace linker script.

A minimal application is:

```rust
#![no_std]
#![no_main]
tiger_rt::entry!(main);
fn main() -> ! {
    tiger_rt::print("Hello from Ring 3\n");
    tiger_rt::exit(0)
}
```

The entry macro establishes SysV stack alignment before calling Rust. Panics
print a diagnostic and exit with code 101. `tiger_rt::Pages` owns an allocation
and releases it on drop; it offers checked Rust slices over mapped user pages.
This is a small native runtime, not the Rust standard library or libc.

## Included programs and evidence

| ELF | Purpose |
| --- | --- |
| `/bin/worker-a.elf` | CPU-bound loop for 350 ms without sleeping/yielding, then wake/exit |
| `/bin/worker-b.elf` | Independently compiled peer of worker A in its own address space |
| `/bin/syscall-test.elf` | ABI, pointers, allocation/free, filesystem, sleep and child spawn/wait assertions |
| `/bin/fault-test.elf` | Deliberate Ring 3 access to supervisor-only kernel memory |
| `/bin/tiger-status.elf` | Continuously publishes desktop text through graphical IPC until terminated |
| `/bin/fault-null.elf` | Null-page read must produce contained PF14/status 142 |
| `/bin/fault-write.elf` | Write to RX text must produce contained PF14/status 142 |
| `/bin/fault-nx.elf` | Execute a private RW+NX heap page; must produce PF14/status 142 |
| `/bin/fault-syscall.elf` | Unsupported fast SYSCALL must produce UD6/status 134 |
| `/bin/fault-privileged.elf` | CLI at CPL3/IOPL0 must produce GP13/status 141 |

The worker loops read TIME but never request a scheduling point while busy.
Kernel timer-preemption counters and both completion messages are required to
establish preemptive execution. A heartbeat alone would not prove this.
The two workers keep different x87 and XMM15 bit patterns live across the busy
loop and check both on completion, exercising floating-point state isolation.
The syscall test also repeats allocation/free 128 times, checks zeroing and
address reuse, and waits on a child after its address space has been reclaimed.
It launches each hostile ELF and checks its fault exit code before reporting
`isolation probes PASS null write NX syscall privileged`.
`syscall-test` exits nonzero at its first failed assertion. Build success is not
a substitute for QEMU execution; actual integration results are recorded in
STATUS.md and the test logs.
