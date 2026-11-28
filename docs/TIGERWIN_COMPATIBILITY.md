# TigerWin compatibility matrix (Phase 42)

This document records what TigerWin actually executes and what it does not.
It is deliberately narrower than a claim of Windows compatibility. The test
oracle is the serial log, the QEMU screen, and the exact PE bytes listed below;
a host-side simulation is never used as evidence.

## Runtime model

TigerWin is `/bin/tigerwin.elf`, an ordinary TigerOS Ring 3 ELF. It maps a
PE32+ image into its own address space, applies relocations, resolves imports
from native PE DLLs or built-in compatibility thunks, and transfers control to
the PE entry point with the Microsoft x64 ABI (`__attribute__((ms_abi))`).
The TigerOS kernel still owns memory, scheduling, interrupts and hardware. No
Windows kernel, Wine, Linux kernel or recompilation is involved.

A GUI PE is not translated into a TigerOS widget application. Its own
`RegisterClassExW`/`CreateWindowExW` path opens a TigerGlass client window, its
`WNDPROC` is invoked through an ms_abi callback, and its GDI calls write the
same ARGB surface that TigerGlass presents. Shell input events are translated
to `WM_*` messages and dispatched back into the PE.

## Status vocabulary

- **SUPPORTED**: implemented and exercised by the Phase 42 acceptance gate.
- **PARTIAL**: implemented for a defined subset, with the limit recorded here.
- **MISSING**: not implemented; a genuine call fails rather than pretending.
- **BLOCKED**: cannot be made correct without a larger architectural facility.
- **TESTED**: a real PE was executed (or, for a third-party probe, the loader
  reached a precise import failure) and the result is recorded.

## Verified binaries

All hashes are SHA-256 of the bytes used by the gate. Fixture sources and
`SHA256SUMS` live in `userland/tests/tigerwin`.

| Binary | SHA-256 | Result |
| --- | --- | --- |
| `hello.exe` | `74a57acf936883fd194d273ee6cf41bf7237ee222be71a85fc8ea1d07f293ae5` | `Hello from Windows EXE on TigerOS`, exit 0 |
| `args.exe` | `2b87e406dd4513dbd67816c8d6a0397f41b7fb5652d5852d6674c4bf39495cc4` | argc/argv/UTF-16 environment, exit 7 |
| `file.exe` | `a40d2d13c4a9985ea4657650af2e46dc091dd6db6799d66f3f5920001897d899` | file I/O, heap and VirtualAlloc, exit 0 |
| `reloc.exe` | `ff5dbe99590e954a5f2bc1fecc651a07edf761dfd32a86e7f11838095d8ac0a1` | base relocation, exit 0 |
| `tls.exe` | `dc7c283e2847a80b98fbfc11ee9bd70b72ebc3c2b50c5da1dc85f188662e2d42` | PE TLS directory/template/index and attach callback; GS-relative TLS reads/writes, exit 0 |
| `threadtls.exe` | `a24a504c80ca97d2b719a11c0bd864ba0028a8ad8e847bc7e5ba727254c947c7` | two real Windows threads, distinct TEB/TLS-array/TLS values, per-thread attach/detach callbacks, main value unchanged, exit 0 |
| `crash.exe` | `b6f67177ba4057eb40cc4ec8786b946085aa8bfe4252d8ded894b284e7608015` | contained page fault, exit 142 |
| `helper.dll` | `274c44a47b23e928cc363da39c158a0b82e2ba62ebc05c963e04230b84ab2d1a` | PE DLL export/DllMain |
| `dlltest.exe` | `34fb4214a589540c73e20fded1131c8d74c9533ad0b81421ecbb322a1a665788` | DLL import plus LoadLibrary/FreeLibrary |
| `missing.exe` | `7e2f2d7eb9e11118de27fc35b536f1798cb54596835398a3a569960fe659dfc3` | missing DLL diagnostic, exit 127 |
| `bad*.exe` | hashes in `SHA256SUMS` | malformed/W^X/overlap/import/relocation rejection |
| `invalid.exe` | `1f570f3f5ba7277bc46df7d95d8bf2c6b911092b669c75b2260585b58a013cbc` | bogus HANDLE/HMODULE rejection |
| `forward.dll` | `fda55b1703b79f9bde1545cc61e1f4b80bf1f92dca6e776c05aa2d6942541d84` | export forwarder to `helper.helper_add` |
| `forwardtest.exe` | `ded01475184d827f15a8dfa87913a140b79dc4abd8639e8f2594b590b260bed6` | forwarded export resolves to 42 |
| `registry.exe` | `bf6bbf61e6115872cda1768a37b768d5f196f3b7ce08c685bb619462163e7cd9` | HKCU create, then `RegOpenKeyExW` read across a second process |
| `gui.exe` | `30363237488ce06d9ddebad06526fb1fedb69d5305ad4dd59d33df381601f5a3` | genuine GUI PE, TigerGlass window, GDI, click, space, WM_CLOSE |
| third-party `notepad-x64.exe` | `7f2ebe9a4daa3817690a0f83a3980a4fd5d831674d7246630b68f9c93c9cda5d` | parsed; blocked at unresolved `KERNEL32.dll!MulDiv`; no execution claimed |

`gui.exe` is built from `userland/tests/tigerwin/gui.c` with MinGW-w64 GCC
16.1.0, `-Wl,--subsystem,windows`, custom entry `entry`, no CRT. Its imports are
USER32, GDI32 and KERNEL32 only. It registers `TigerWinGui`, creates a 480x320
client area, paints with `TextOutW`, `FillRect`, `Rectangle`, `SelectObject`
and `CreateSolidBrush`, counts real clicks and space presses, invalidates its
window, and closes through `DestroyWindow`/`PostQuitMessage`.

Evidence from the passing run:

- window: `wm: open window 2 "TigerWin GUI" at (184, 100) 482x357`;
- screenshots: `build/tigerwin/screenshots/p10-win32-gui-{initial,click,key}.png`;
- 494 framebuffer pixels changed after one real left click;
- 112 pixels changed after one real space event in an earlier run, and 665 in
  the final run;
- closing the TigerGlass title button produced exit status 0;
- the process freed 108 frames on reaping, with no kernel exception/panic.

`tls.exe` is built from `userland/tests/tigerwin/tls.c` with the same MinGW-w64
GCC 16.1.0, custom entry and no CRT. It declares its own `_tls_used` directory
because the `-nostdlib` link has no CRT TLS symbol; the template is 8 bytes of
non-zero data (`1234` at offset 4), and the callback array is in `.rdata` with
DIR64 relocations. It exports both `tls_value` and `_tls_value` labels so the
same fixture works regardless of the C TLS symbol decoration.

Evidence from the passing Phase 42 run (`build/tigerwin-threads5.log`, 50
checks, 0 failures; serial log `build/tigerwin/serial.log`):

- process: `spawn pid=22 ... entry=0x403000` at 24.285, `ring3: entered pid=22 ... cs=0x23` at 24.297;
- process: `exit pid=22 tigerwin status=0` at 24.303 (about 18 ms in Ring 3
  under TCG), `freed_frames=116`;
- terminal: first output 90 ms after program start, at 24.376:

```
tls: cb=1 reason=1 template=1234 initial=1234 slot=1234 addr=1 first=4321 second=99 gs=1
```

The fields mean: the attach callback ran once with `DLL_PROCESS_ATTACH`; the
non-zero template arrived as 1234; the TEB TLS slot and the module index agree;
`&tls_value` is non-null; a mutation to 4321 persisted across a call and a
second write produced 99; the TEB self pointer and TLS array are visible. This
is real `gs:[0x58]`/`gs:[0x30]` execution against `IA32_GS_BASE`, not an
emulation shim.

`threadtls.exe` is built from `userland/tests/tigerwin/threadtls.c` with the
same MinGW-w64 GCC, custom entry and no CRT. Its 12-byte template contains
`tls_value = 1234` and `tls_callback_seen = 0`; the callback records
`DLL_PROCESS_ATTACH`, `DLL_THREAD_ATTACH` and `DLL_THREAD_DETACH` in atomics
and writes a reason marker into the current thread's TLS block. The image
imports `CreateThread`, `WaitForSingleObject` and `CloseHandle` and calls the
real kernel thread primitive through TigerWin's pthread layer.

Evidence from the passing Phase 42 run (`build/tigerwin-threads5.log`, 50
checks, 0 failures; serial `build/tigerwin/serial.log`):

```text
[26.716732] process: spawn pid=23 ... tigerwin entry=0x403000
[26.734018] process: thread pid=23 tid=36 entry=0x415618 ...
[26.744486] process: thread pid=23 tid=37 entry=0x415618 ...
[26.775921] process: thread exit tid=36 pid=23 tigerwin-thread-1 status=0
[26.776209] process: thread exit tid=37 pid=23 tigerwin-thread-2 status=0
[26.838601] terminal: output: threads: created=1 started=2 passed=2 attach=2 detach=2 proc=1 main=4369 t1=8192 t2=8193 ids=1 teb=1 proc_detach=1
[26.838890] terminal: ran 1 program(s): exit status 0
```

The two worker tids (36 and 37) are distinct real kernel threads. Each wrote a
distinct value (`0x2000`, `0x2001`) through its own GS-relative TLS block and
read it back after a release barrier; the main thread's `0x1111` (4369 in the
log) stayed unchanged. `attach=2`/`detach=2` are the two worker callbacks,
`proc=1` is the main thread's process attach, `proc_detach=1` is its
`DLL_PROCESS_DETACH` callback (emitted by the callback during `ExitProcess`),
`ids=1` confirms distinct Windows thread ids, and `teb=1` confirms distinct
`gs:[0x30]` TEB self pointers and `gs:[0x58]` TLS-array pointers for the main
thread and both workers. TLS is now per-thread for threads created with
`CreateThread`; dynamic `TlsAlloc` and `ExitThread` are still open.

## Matrix

| Area | Status | Verified detail |
| --- | --- | --- |
| PE32+ DOS/NT/optional/section validation | SUPPORTED | AMD64, bounds, alignment, overlap, W^X, import/reloc bounds |
| Section mapping, BSS, read-only headers | SUPPORTED | `mmap` + section protection |
| DIR64 and HIGHLOW relocations | SUPPORTED | altered-base `reloc.exe` |
| Imports by name | SUPPORTED | KERNEL32/NTDLL/SHELL32/USER32/GDI32/ADVAPI32 and PE DLLs |
| Imports by ordinal from a PE DLL | PARTIAL | export ordinal lookup exists; no ordinal-built fixture yet |
| Built-in ordinal imports | MISSING | built-in thunks are name-indexed |
| Multiple imported DLLs / dependency order | SUPPORTED | GUI imports three DLLs; `dlltest` imports helper + kernel32 |
| Export forwarding | SUPPORTED | PE forwarder loads `helper.dll` and resolves `helper.helper_add` |
| Delay-loaded imports | MISSING | loader rejects/fails rather than faking |
| DllMain attach | SUPPORTED | helper DLL initialized before dependent entry |
| DllMain detach / module references | PARTIAL | `FreeLibrary` refcount + detach path implemented; detach not yet fixture-tested |
| `LoadLibraryA/W`, `FreeLibrary` | PARTIAL | real module load/refcount; built-ins are permanent |
| `GetProcAddress`, `GetModuleHandleA/W` | SUPPORTED | invalid modules return failure/error, not a fake pointer |
| Circular/missing dependency diagnostics | PARTIAL | missing DLL/import are bounded and named; cycle handling is not exhaustively tested |
| TLS directory / callbacks | SUPPORTED | template VA/size, `AddressOfIndex`, bounded callback array, per-thread template copy; process/thread attach and detach callbacks; `tls.exe` and `threadtls.exe` verify GS-relative reads/writes and independent values |
| TEB / PEB / GS base | PARTIAL | one 4 KiB TEB per thread (Self, stack, IDs, TLS pointer), 256-byte PEB (image base), real per-thread `SET_GS_BASE`; remaining TEB/PEB fields are not implemented |
| `CreateThread`, thread wait/close | PARTIAL | real kernel threads through pthreads, per-thread TEB/TLS blocks, `WaitForSingleObject` thread handles and `CloseHandle`; no `ExitThread`, priorities, suspend/resume or remote threads |
| SEH / C++ unwinding | BLOCKED | no Windows unwind tables/dispatcher |
| KERNEL32 console/file/heap/Virtual* | PARTIAL | the console fixture set; no console input events |
| Typed Windows HANDLE table | SUPPORTED | files, modules, GDI, windows, registry; invalid handles fail |
| Process creation | MISSING | no `CreateProcessA/W` |
| Events, mutexes, waits, synchronization | PARTIAL | thread-handle wait only; no events, mutexes, critical sections, semaphores or wait-all |
| Command line, environment, cwd | PARTIAL | UTF-16 command line/environment; sandboxed cwd |
| Time/tick/performance counters | PARTIAL | Sleep/tick/QPC subset |
| UTF-8/UTF-16 conversion | SUPPORTED | fixture arguments/console/GUI strings |
| MSVCRT / UCRT / CRT startup | MISSING | custom-entry images only; no `_initterm`, `__getmainargs`, etc. |
| Global constructors / CRT termination | MISSING | depends on missing CRT startup |
| USER32 window classes/windows | PARTIAL | W path tested; A wrappers compiled but not acceptance-tested |
| `GetMessage`/`PeekMessage`/`Translate`/`Dispatch` | SUPPORTED | blocking loop, queue and WM_QUIT |
| `SendMessage`/`PostMessage`/`PostQuitMessage` | PARTIAL | synchronous/queued subset |
| `DefWindowProc`, `DestroyWindow`, `ShowWindow`, `UpdateWindow` | SUPPORTED | fixture close path |
| `WM_CREATE`, `WM_PAINT`, `WM_CLOSE`, `WM_DESTROY` | SUPPORTED | fixture exercises all four |
| Keyboard and mouse messages | SUPPORTED | real QMP pointer/space input, pixel-verified |
| `MessageBoxA/W` | PARTIAL | native TigerGlass modal implementation; not in gate |
| GDI `BeginPaint`/`EndPaint`/`GetDC`/`ReleaseDC` | SUPPORTED | fixture uses Begin/EndPaint |
| GDI text/rect/brush/select/delete | SUPPORTED | fixture uses all listed calls |
| GDI fonts, pens, clipping, bitmaps, printing | MISSING | no font engine, printer DC or bitmap API |
| C: drive mapping / backslash paths | PARTIAL | confined to `/home/tiger/.tigerwin/C`; `..` and UNC rejected |
| File create/read/write/seek/delete/attributes | PARTIAL | byte-oriented fixture coverage; sharing/access fidelity limited |
| UTF-16 paths | PARTIAL | converted to UTF-8; no normalization/case-folding guarantee |
| Directory enumeration | MISSING | no `FindFirstFile`/`FindNextFile` |
| Registry | PARTIAL | HKCU only; open/create/query/set/delete; REG_SZ/EXPAND_SZ/BINARY/DWORD; persistent per-user file |
| Registry ACL/protected namespaces | MISSING | HKLM/protected keys are denied, not implemented |
| Console applications | SUPPORTED | custom-entry fixtures |
| Graphical applications | SUPPORTED | controlled GUI PE on TigerGlass |
| `.exe` Terminal association | SUPPORTED | gate launches a bare `.exe` path through TigerWin |
| `.exe` Tiger Files association | PARTIAL | maps `.exe` to the Windows handler and starts `/bin/tigerwin.elf`; compile-checked, not GUI-driven by the gate |
| Third-party applications | BLOCKED | Notepad parses but stops at `MulDiv`; no run claim |
| 32-bit/WoW64 | MISSING | PE32 rejected |
| .NET, DirectX, Windows drivers, anti-cheat | NOT SUPPORTED | never presented as supported |

## Third-party result

The unchanged MIT-licensed `wesmar/notepad` x64 release was added as
`notepad-x64.exe` (source and license in
`userland/tests/tigerwin/thirdparty/NOTICE.md`). TigerWin parsed its PE headers
and import table, then reported:

```
tigerwin: /opt/tigerwin/notepad-x64.exe: unresolved import KERNEL32.dll!MulDiv
```

The image also imports COMDLG32, SHELL32, SHLWAPI, ADVAPI32, menu/tray/font and
printing APIs outside this phase. It is therefore recorded as **BLOCKED**, not
as a working third-party application. The gate checks the precise diagnostic so
the probe cannot silently turn into a false success.

## Security and resource behavior

- PE parsing and execution remain in Ring 3; the kernel has no compatibility
  hooks or Windows driver interface.
- W^X is checked at load; headers are read-only; relocations/IAT writes are
  bounded.
- Windows `HANDLE` values are not TigerOS descriptors. Each table type is
  checked; invalid file/module/GDI/window/registry handles fail.
- Windows paths are confined to a per-user TigerWin root; `..` traversal and
  UNC paths are rejected. Registry storage is a compatibility file, separate
  from TigerOS system configuration.
- GUI surfaces are owned by the TigerWin process; closing the window releases
  its TigerGlass surface and the process is reaped normally.
- A PE page fault remains contained to the Windows process (`crash.exe`).

## Observed performance (QEMU TCG, 512 MiB fixture)

- TLS fixture: about 30 ms from `ring3: entered` to `exit status=0` under QEMU
  TCG, including callback, GS TLS reads/writes, formatting and output. The PE
  parser/mapper runs inside `tigerwin.elf`, so the kernel `loader:` timings in
  the serial log are not attributable to this image.
- Per-thread TLS fixture: about 121 ms from process start to terminal first
  output, including two kernel threads, two TEB/TLS setups and two joins under
  QEMU TCG.

These are observations, not native-hardware claims:

- `hello.exe`: first console output 26-200 ms after process start across runs
  (Terminal scheduling included); typical steady-state runs 26-27 ms.
- GUI: TigerGlass reported the `TigerWin GUI` window 76 ms after the process
  was started (log timestamps 55.436 s to 55.513 s).
- GUI process cleanup: 108 frames freed on reaping; no kernel exception.
- The fixture initramfs was 2,875 KiB and boot payload 6,166 KiB. TigerWin is
  installed only in the labelled large-payload test image, not in the 128 MiB
  product image.

## How to reproduce

```sh
cargo xtask tigerwin --tcg --mem 512
```

The gate currently has 50 checks. It copies the exact hashes above into
`/opt/tigerwin`, boots a labelled 512 MiB QEMU fixture, launches the PEs through
Tiger Terminal, drives real QMP input, and inspects serial output and QEMU
screenshots. The full serial log and screenshots are under
`build/tigerwin/`.

## Remaining work

The next meaningful milestone is not another pile of success stubs. It is:

1. MSVCRT/UCRT-compatible startup (`__getmainargs`, `_initterm`, heap, stdio,
   termination) exercised by an unmodified CRT-linked Hello World.
2. Synchronization objects, `ExitThread`, dynamic TLS and process creation.
3. A larger USER32/GDI32 surface (menus, controls, fonts, `FindFirstFile`,
   sharing/access semantics) driven by a real third-party application trace.
4. Only after those: COM, Winsock, printing and broader application support.

No part of this document should be read as .NET, DirectX, driver, anti-cheat,
or general Windows application compatibility.
