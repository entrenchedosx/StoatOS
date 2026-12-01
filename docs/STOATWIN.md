# StoatWin: Windows x64 PE execution

StoatWin is a userspace Windows executable compatibility subsystem. A real
PE32+ image is mapped and executed by an ordinary StoatOS Ring 3 process; it is
not translated to ELF, recompiled, run by Wine, or executed on the host.

Phase 42 adds real Windows threads: `CreateThread` runs on StoatOS's kernel
thread primitive, and every thread receives its own TEB, real GS base, TLS slot
array and copy of each module's TLS template. Phase 41 added the runtime
foundation CRT-linked images need: a real Ring 3 GS base through the
`SET_GS_BASE` syscall, a minimal TEB/PEB, and PE TLS directory handling with
template copying, `AddressOfIndex`, and process attach/detach callbacks.
Phase 40 extended the Phase 39 console loader into a
small Windows application runtime: native PE DLL exports (including
forwarding), module references, a typed handle table, a confined Windows
filesystem namespace, a user registry store, and a genuine USER32/GDI32 window
path presented by StoatGlass. It is still a narrow subset, not a general
Windows compatibility claim. See
[`STOATWIN_COMPATIBILITY.md`](STOATWIN_COMPATIBILITY.md) for the exact matrix
and tested hashes.

## Architecture

```
Stoat Terminal / Files (explicit launch request)
        |
        v
/bin/stoatwin.elf  (native StoatOS ELF, userspace)
  PE parser and bounds checks
  image mapping at the PE ImageBase
  base relocations
  import/export resolution, export forwarding, DLL loading
  W^X section protection
  per-thread TEB + real GS base, PE TLS blocks and callbacks
  CreateThread -> pthread/kernel thread, one TEB and TLS array per thread
  Windows x64 ABI thunks
  USER32/GDI32 message and paint translation
        |
        +--> StoatGlass window, GDI surface, pointer/keyboard events
        v
Windows x64 PE entry point (Ring 3, same process)
```

The kernel gains one narrow primitive, `SET_GS_BASE` (call 136): it validates a
user-half, 16-byte-aligned address and loads the real `IA32_GS_BASE` on context
switch. StoatWin otherwise uses the existing `mmap`, `mprotect`, filesystem,
process and scheduler interfaces. PE machine code, the runtime and
the compatibility thunks all share one address space (the Windows process); a
PE cannot reach kernel memory or another process's address space.

The loader performs these steps before entering the image:

1. Read the complete file into userspace and validate DOS `MZ`, `e_lfanew`, the
   `PE\0\0` signature, machine `0x8664`, PE32+ optional header, section table,
   image size and header size.
2. Accept console and GUI subsystems, reject other subsystems, malformed
   sections, overlapping sections, raw data outside the file, zero/oversized
   images, unaligned images/sections, W+X sections, malformed directories and
   malformed or out-of-image TLS directories.
3. Reserve the PE `ImageBase` with `MAP_FIXED` anonymous read/write memory.
4. The anonymous mapping is zero-filled by the kernel; copy raw section data
   and leave BSS tails zero, so no host/process data can leak into the image.
5. Apply `IMAGE_REL_BASED_DIR64` and `IMAGE_REL_BASED_HIGHLOW` relocations.
   Unsupported types and out-of-image targets are fatal.
6. Resolve imports by name (and PE DLL exports by ordinal). Built-in
   KERNEL32/NTDLL/SHELL32/USER32/GDI32/ADVAPI32 thunks are used for supported
   APIs; real PE DLLs are mapped recursively, their exports resolved, and
   `DllMain(DLL_PROCESS_ATTACH)` called once before the dependent image runs.
   An exported address in the export directory is treated as a forwarder and
   resolved through the named built-in or PE DLL (loading the target if needed).
7. Give every section the union of its page protections and make headers
   read-only. Writable executable memory is never created; executables are
   W^X at all times except the initial read/write mapping before protection.
8. Call the PE entry point using the Windows x64 ABI. A GUI entry point may
   block in `GetMessageW` while StoatGlass dispatches input.

The runtime runs with the same StoatOS scheduler, filesystem, page allocator and
hardware drivers as every other userspace program.

## Windows x64 ABI

Every Win32 thunk and the PE entry call is declared `__attribute__((ms_abi))`.
Clang emits the Microsoft x64 ABI for those calls: RCX/RDX/R8/R9 arguments,
the 32-byte shadow space, 16-byte stack alignment at call boundaries, and the
Microsoft non-volatile register set. The loaded PE calls its imports through
the normal Windows IAT; those entries point at the ms_abi thunks.

`WNDPROC` callbacks are invoked through a `WNDPROC` function pointer declared
with the same ABI. The GUI fixture is compiled by MinGW-w64 using the real
Windows SDK headers and calls `RegisterClassExW`, `CreateWindowExW`,
`GetMessageW`, `DispatchMessageW`, `BeginPaint`, `EndPaint`, `TextOutW` and
`Rectangle`; the callback returns through the Windows x64 convention.

UTF-16 strings are passed as 16-bit units. `WriteConsoleW` converts UTF-16
(including surrogate pairs) to UTF-8 for a StoatOS console pipe; `WriteFile`
remains byte-oriented, as it is on Windows.

### Deliberate limitations

StoatWin has real per-thread TEB/GS/TLS for the main thread and threads created
with `CreateThread`. It does **not** claim a complete Windows TEB/PEB, dynamic
TLS (`TlsAlloc`), `ExitThread`, thread priorities/suspend, `CreateProcess`,
SEH/unwinding, APCs, fibers, or a real Windows loader lock. C++ exceptions /
`__try` / stack unwinding from PE code are not supported and must not be
described as working. The Microsoft C runtime is not implemented; the
supported target is a custom-entry image whose imports are covered by the
compatibility tables.

`FreeLibrary` is not a success stub: it decrements the module reference count,
runs `DllMain(DLL_PROCESS_DETACH)` when the last reference is released, and
unmaps a non-main PE module. Built-in modules are process-lifetime system
tables and are never unmapped.

## GUI and message translation

`CreateWindowExW` opens a normal StoatGlass client window (APP identity) with
the requested client dimensions and title. The runtime owns:

- a class registry keyed by the wide class name and its `WNDPROC`;
- a window table with class, title, client rectangle, current brush and paint
  state;
- a bounded Windows message queue and `WM_QUIT` state;
- a typed HDC/brush object table.

`GetMessageW` polls StoatGlass events and translates:

- pointer down/up/move to `WM_LBUTTONDOWN`/`WM_LBUTTONUP`/`WM_RBUTTONDOWN`/...
  and `WM_MOUSEMOVE`;
- key events to `WM_KEYDOWN` plus `WM_CHAR` through `TranslateMessage`;
- window-close to `WM_CLOSE`;
- resize/focus to `WM_SIZE`/`WM_ACTIVATE`.

`WM_PAINT` is generated when the window is invalidated. The PE procedure paints
through `BeginPaint`/`EndPaint`; `EndPaint` presents the StoatGlass surface.
`WM_CLOSE` normally reaches `DestroyWindow`/`PostQuitMessage`, after which
`GetMessageW` returns zero and the PE exits. The fixture verifies that the
window is visible, that a real click and space press change GDI pixels, and
that the title-button close exits with status 0.

## Windows filesystem namespace

Windows paths are confined to `/home/stoat/.stoatwin/C`:

- `C:\` maps to that root;
- `/` and `\` separators are normalized;
- relative paths are rooted in the app namespace;
- UNC paths and `..` traversal are rejected with `ERROR_ACCESS_DENIED`.

File handles are entries in a typed Windows handle table, not StoatOS file
descriptors. `CreateFileW`, `ReadFile`, `WriteFile`, `SetFilePointer`,
`GetFileSize`, `DeleteFileW`, `CreateDirectoryW` and `GetFileAttributesW` are
implemented for the fixture scope. Directory enumeration and full Windows
sharing/access fidelity are not implemented.

## Registry foundation

StoatWin has a small user-scoped registry store persisted at
`/home/stoat/.stoatwin/registry.txt`:

- `HKEY_CURRENT_USER` only; HKLM/protected roots are denied;
- `RegCreateKeyExW`, `RegOpenKeyExW`, `RegCloseKey`;
- `RegSetValueExW`, `RegQueryValueExW`, `RegDeleteValueW`;
- REG_SZ, REG_EXPAND_SZ, REG_BINARY and REG_DWORD (with validation);
- handle ownership and bounded value sizes.

The `registry.exe` fixture writes a value in one Windows process and reads it
back in a second process. This is a compatibility store, not StoatOS system
configuration and not a general registry/ACL implementation.

## Thread-local storage

Each thread has a 4 KiB TEB and a 256-byte process-wide PEB, and its real GS
base points at its own TEB before any PE code runs. The fields the loaders and
TLS sequence need are present: `NT_TIB.Self`, stack base/limit, process/thread
IDs, `ThreadLocalStoragePointer` at `+0x58`, and `ProcessEnvironmentBlock` at
`+0x60` (the PEB carries `ImageBaseAddress`). This is the standard x64 layout,
so a compiler's `gs:[0x58]` TLS-index load and `gs:[0x30]` self lookup are
ordinary instructions, not trapped or rewritten.

For each module with a TLS data directory, the loader validates the template
and index VAs against the image, the zero-fill size and the callback array,
then allocates an aligned block and copies the raw template **for every live
thread**, zeroes the fill, writes the module's index to `AddressOfIndex`, and
stores each block in that thread's TEB TLS pointer array. A thread created
later gets a fresh copy of every module's template at creation. TLS callbacks
receive `DLL_PROCESS_ATTACH` for the main thread, `DLL_THREAD_ATTACH` for each
created thread before its start routine, and the matching detach reason on
thread exit and process/module teardown. The work is generic for any
conforming PE; nothing keys off a fixture.

The `tls.exe` fixture declares its own `_tls_used` directory and non-zero
template, registers a callback, reads and mutates its `__declspec(thread)`
value, checks the value survives calls, and verifies `&tls_value`, the TEB and
its TLS slot pointer. The passing run printed:

```
tls: cb=1 reason=1 template=1234 initial=1234 slot=1234 addr=1 first=4321 second=99 gs=1
```

`threadtls.exe` creates two real Windows threads with `CreateThread`. Both
workers read the template `1234`, write distinct values (`8192` and `8193`)
through their own GS-relative blocks, and read them back; the main thread's
`4369` stays unchanged. The callback reports `attach=2 detach=2 proc=1` and
appends `proc_detach=1` from `ExitProcess`; the kernel log shows distinct tids
and native FS bases for the two workers.

```
threads: created=1 started=2 passed=2 attach=2 detach=2 proc=1 main=4369 t1=8192 t2=8193 ids=1 teb=1 proc_detach=1
```

## Compatibility matrix

The full status table is in
[`STOATWIN_COMPATIBILITY.md`](STOATWIN_COMPATIBILITY.md). In summary:

- **SUPPORTED**: PE validation, relocations, named imports, PE export
  forwarding, DllMain attach, console file/heap APIs, UTF conversion, the
  tested USER32/GDI32 window path, real pointer/key input, WM_CLOSE and exit,
  PE TLS directory/template/index/callbacks, GS-based `__declspec(thread)`,
  `CreateThread` and independent per-thread TLS blocks;
- **PARTIAL**: TEB/PEB fields, thread handles/waits, module reference/detach,
  built-in module coverage, GUI ANSI wrappers, filesystem semantics, registry,
  MessageBox, some runtime APIs;
- **MISSING/BLOCKED**: SEH, CRT startup, `ExitThread`, dynamic `TlsAlloc`,
  synchronization, process creation, delay imports, directory enumeration,
  fonts/printing, 32-bit/WoW64;
- **BLOCKED (third-party)**: the MIT-licensed Notepad x64 release is parsed but
  stops at `KERNEL32.dll!MulDiv`; its broader USER32/COMDLG32/printing imports
  are outside this phase.

This is not a claim that arbitrary Windows programs run. Do not describe a
Windows application as compatible until it has been executed and its behavior
checked.

## User experience

The Terminal recognizes an explicitly named `.exe`:

```
/opt/stoatwin/gui.exe
```

The Terminal routes that explicit request to `/bin/stoatwin.elf`. Stoat Files
maps the same extension to its Windows-program handler and starts the runtime
with the selected image path; opening the file is always a user action. A PE is
never executed because it was merely downloaded or associated. Malformed
images, missing DLLs, unresolved APIs and unsupported subsystems are reported
by the runtime with the image or DLL/API name. A `.exe` receives no extra
privilege beyond the ordinary Ring 3 runtime process.

## Fixtures and acceptance

`userland/tests/stoatwin` contains the exact MinGW-w64-produced PE bytes and
their sources. `SHA256SUMS` and `xtask/src/stoatwin.rs` pin every byte used by
the gate. `userland/tests/stoatwin/thirdparty/NOTICE.md` records the
third-party Notepad provenance and license.

Run the gate with:

```
cargo xtask stoatwin --tcg --mem 512
```

It boots a labelled 512 MiB test image with the fixtures at `/opt/stoatwin`,
executes them through Stoat Terminal, drives real QMP mouse/keyboard input for
the GUI fixture, and checks serial output plus QEMU screenshots. The `.exe`
Terminal association is gate-tested; the Stoat Files association uses the same
runtime and is compile-checked, but the gate does not drive the Files UI. The
image is a test fixture, not the 128 MiB Desktop product image; StoatWin is
deliberately installed as an extra app only in this large-payload fixture.

The gate currently reports 50 checks. It covers:

- minimal console `hello.exe` and exit 0;
- UTF-16 arguments/environment (`args.exe`) and exit status 7;
- `CreateFileW`/`WriteFile`/`ReadFile`, heap and `VirtualAlloc` (`file.exe`);
- a real PE DLL export and `DllMain` (`dlltest.exe` + `helper.dll`), including
  `LoadLibraryW`/`FreeLibrary`;
- a forwarded export through `forward.dll` to `helper.dll`;
- a relocated image loaded at `0x150000000` (`reloc.exe`);
- missing DLL and malformed/truncated PE diagnostics;
- writable-executable, overlapping-section, invalid-import and unsupported
  relocation rejection;
- invalid Windows handles/modules (`invalid.exe`);
- a user registry write and read across two Windows processes;
- a PE32+ image with a TLS directory and callbacks whose GS-relative
  `__declspec(thread)` value initializes and mutates correctly (`tls.exe`);
- two real Windows threads with independent TLS blocks, per-thread
  attach/detach callbacks and an unchanged main-thread value (`threadtls.exe`);
- a PE page fault contained to its process while the desktop survives;
- two separate Windows process launches;
- an explicit `.exe` Terminal association;
- the ordinary native ELF path in the same Terminal;
- the third-party Notepad import diagnostic;
- a genuine GUI PE: window creation, GDI pixels, real click, real space, and
  clean WM_CLOSE exit.

The host never supplies a simulated Windows API response: the PE executes its
own machine code and calls the real thunks.

## Security

- PE images are untrusted Ring 3 processes. No kernel access is granted for
  compatibility.
- Image and import/relocation parsing is in userspace.
- All image/file range arithmetic is checked before dereference; images are
  capped at 512 MiB, sections at 96, and import thunk scans are bounded.
- W^X is preserved; headers become read-only; no page is made W+X.
- Relocations and IAT writes are bounds checked.
- Windows paths cannot escape the per-user compatibility root; UNC and `..`
  are denied. Registry keys are HKCU-only and bounded.
- Window/HDC/brush/file/module/registry handles have explicit types and
  invalid handles fail with Win32 errors rather than being dereferenced.
- `SET_GS_BASE` accepts only zero or a 16-byte-aligned user-half address; the
  kernel switches the real GS base per task and clears it for tasks without
  one, so a PE cannot point GS at kernel memory.
- `ExitProcess` and natural process faults terminate only the Windows process;
  the existing StoatOS fault containment and frame cleanup remain in force.
- `.exe` files are never auto-executed by association or download; the user (or
  a test) must explicitly name them.

TIG-SEC-002 and unrestricted SMP remain out of scope for this phase.

## Next milestones

1. MSVCRT/UCRT-compatible startup and a conventional CRT-linked Hello World.
2. Synchronization, `ExitThread`, dynamic `TlsAlloc`/`TlsFree` and process
   creation.
3. Directory enumeration, sharing/access semantics, menus, controls and a
   larger USER32/GDI32 font surface driven by a third-party trace.
4. COM, Winsock and printing only after the above.

Each is a separate milestone with its own fixtures. No broad application or
gaming compatibility claim follows from the console/GUI/TLS slice.
