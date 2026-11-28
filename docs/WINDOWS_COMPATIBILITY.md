# Windows executable compatibility: TigerWin audit

This is the audit required by the TigerWin mission. It records what the
current tree actually implements, what it does not, and the order in which the
gaps have to be closed. The detailed, per-feature test matrix remains in
[`TIGERWIN_COMPATIBILITY.md`](TIGERWIN_COMPATIBILITY.md).

**Evidence status.** The last executed evidence is the Phase 41 acceptance run
of 2026-11-28: **48 checks, 0 failures**, log `build/tigerwin-tls5.log`, serial
`build/tigerwin/serial.log`. That run added the TLS acceptance image, which
printed:

```
tls: cb=1 reason=1 template=1234 initial=1234 slot=1234 addr=1 first=4321 second=99 gs=1
```

and exited 0 (`process: exit pid=22 tigerwin status=0`). Statements below about
unimplemented areas remain source inspection, not runtime claims. The runtime
command is the same gate:

```sh
cargo xtask tigerwin --tcg --mem 512
```

It boots a 512 MiB QEMU fixture, launches the pinned PE bytes through Tiger
Terminal, drives real QMP input for the GUI image, and checks serial output and
screenshots. That is a substantial host memory commitment; do not start it in
the background while the machine is needed for something else.

## 1. Architecture as implemented

```
/bin/tigerwin.elf  (ordinary Ring 3 TigerOS ELF)
  PE parser + bounds checks
  image mapping at ImageBase (MAP_FIXED)
  DIR64/HIGHLOW relocations
  import/export resolution, forwarding, recursive PE DLLs
  W^X section protection
  TEB/PEB, real GS base, PE TLS template/index/callbacks
  Microsoft x64 ABI thunks
  USER32/GDI32 message and paint translation
        |
        v
PE32+ entry point (same Ring 3 process, original machine code)
```

There is no kernel-side Windows layer, no Wine, no Linux, no recompilation and
no host forwarding. The loader is a single C userspace program:
`userland/programs/tigerwin.c` (4,399 lines). The acceptance gate is
`xtask/src/tigerwin.rs` (483 lines).

Implemented loader behavior:

- DOS `MZ`, `e_lfanew`, `PE\0\0`, AMD64 machine, PE32+ optional header,
  section table and data-directory validation (`tigerwin.c:730-800`).
- Section mapping with zeroed BSS tails, read-only headers, and W^X rejection
  (`pe_map`, `pe_validate_sections`, `pe_protect_sections`).
- `IMAGE_REL_BASED_DIR64` and `IMAGE_REL_BASED_HIGHLOW`; unknown relocation
  types are fatal (`pe_apply_relocations`).
- Imports by name, PE DLL exports by name and ordinal, export forwarding, and
  recursive DLL loading with `DllMain(DLL_PROCESS_ATTACH)`.
- Typed Windows handles for files, modules, GDI objects, windows and registry
  keys; bogus handles fail instead of being dereferenced.
- Console subsystem and GUI subsystem entry points. The GUI path creates a
  TigerGlass window and dispatches real pointer/keyboard events as `WM_*`
  messages to the PE's own `WNDPROC`.
- A 4 KiB TEB with `NT_TIB.Self`, stack bounds, process/thread IDs,
  `ThreadLocalStoragePointer` at `+0x58` and a 256-byte PEB at `+0x60`; the
  thread's real `IA32_GS_BASE` is installed by syscall 136.
- PE TLS directory validation (template and index inside the image, bounded
  zero-fill and callback array), aligned template-block allocation and copy,
  `AddressOfIndex` write, TEB pointer-array publication, `DLL_PROCESS_ATTACH`
  callbacks before the entry point, and reverse-order detach callbacks from
  `ExitProcess`/`FreeLibrary`.
- A confined Windows filesystem namespace at `/home/tiger/.tigerwin/C` and a
  per-user compatibility registry at `/home/tiger/.tigerwin/registry.txt`.

Deliberate architectural limits visible in the source:

- AMD64 only. Any other machine and any PE32 optional header are rejected in
  `pe_parse` (`tigerwin.c`); there is no WoW64/32-bit path.
- TLS is installed for the process's single main thread. There is no
  `CreateThread`, so no new-thread block allocation, `TlsAlloc`/`TlsFree`, or
  dynamic TLS; the template plus zero-fill is capped at 16 MiB, and a module's
  callback array must be null-terminated inside the image with at most 16
  callbacks. The TEB/PEB are minimal, not full Windows structures.
- No SEH dispatcher, unwind tables, C++ exceptions or `__try`.
- No delay-load import directory support.
- Built-in exports are name-indexed; `builtin_lookup` ignores the ordinal
  argument, so ordinal imports from built-in DLLs cannot resolve.
- No APC, fiber, loader-lock or thread-local callback machinery.

## 2. Implemented Windows API surface

The built-in table has **113 unique exports** (`tigerwin.c:3957-4072`). Counts
below are source entries; `advapi32.dll!RegOpenKeyExW` appears twice, so the
file has 114 entries for 113 unique names.

| Module | Unique exports | What the surface actually covers |
| --- | ---: | --- |
| `kernel32.dll` | 53 | std handles, file create/read/write/seek/size/delete/attributes, directories create/current, heap, `VirtualAlloc/Free/Protect`, process/thread IDs, `Sleep`, tick/QPC, module load/lookup/name, `GetProcAddress`, `FreeLibrary`, UTF-16/8 conversion, command line/environment, `LocalAlloc`, `OutputDebugString*`, `lstr*` |
| `user32.dll` | 34 | class registration (A/W/Ex), window create/destroy/show/update, message get/peek/translate/dispatch/post/send, quit, window text, client rect, invalidate/validate, begin/end paint, DC get/release, `FillRect`, `MessageBoxA/W`, default window proc |
| `gdi32.dll` | 16 | begin/end paint, DC get/release, `TextOutA/W`, `Rectangle`, `MoveToEx`, `LineTo`, solid brushes, select/delete object, `FillRect`, text color, background mode, stock objects |
| `advapi32.dll` | 6 | HKCU open/create/close/set/query/delete value; REG_SZ/EXPAND_SZ/BINARY/DWORD |
| `ntdll.dll` | 3 | `RtlZeroMemory`, `RtlCopyMemory`, `RtlExitUserProcess` |
| `shell32.dll` | 1 | `CommandLineToArgvW` |

Everything else is absent rather than stubbed: resolution fails with
`ERROR_MOD_NOT_FOUND`/`ERROR_PROC_NOT_FOUND` and a named diagnostic, which is
the correct behavior for an unimplemented API.

## 3. Missing or blocked by area

### Executable loading and runtime

| Area | Status | Consequence |
| --- | --- | --- |
| PE32 (x86) images | MISSING | 32-bit applications cannot load; no WoW64 |
| TEB / PEB / GS base | PARTIAL | real GS base and minimal TEB/PEB (self, stack, IDs, TLS pointer, image base); remaining TEB/PEB fields and new-thread setup absent |
| TLS directory and TLS callbacks | SUPPORTED | template/index/callback validation, per-module block and template copy, attach/detach callbacks; `tls.exe` verifies GS-relative reads/writes on the main thread. No dynamic `TlsAlloc` or second thread yet |
| SEH / unwind / C++ exceptions | BLOCKED | exceptions and `__try` cannot work |
| Delay-loaded imports | MISSING | images using them fail at load or first call |
| Ordinal imports from built-ins | MISSING | only PE DLL exports support ordinals |
| Resources, manifests, SxS | MISSING | icons, version info, common controls v6 activation contexts |
| ASLR/CFG semantics | PARTIAL | fixed `ImageBase` with relocations; no Windows ASLR policy |
| `.pdata`/exception directory | MISSING | OS unwinder cannot walk PE frames (no OS unwinder anyway) |
| Code signing / PE trust | MISSING | no Authenticode verification; files are untrusted Ring 3 code |

### DLLs and API families not present

- `kernelbase.dll`, `msvcrt.dll`, `ucrtbase.dll`, `vcruntime140*.dll`,
  `api-ms-win-crt-*` — no C runtime startup (`__getmainargs`, `_initterm`,
  `exit` internals, stdio, `malloc`/`free` inside the PE). This is why only
  custom-entry fixture images run.
- `ole32.dll`, `oleaut32.dll`, `combase.dll` — no COM initialization, class
  factories, `IUnknown`, IDispatch, BSTR/VARIANT, drag-and-drop.
- `ws2_32.dll`, `mswsock.dll`, `wininet.dll`, `winhttp.dll` — no Winsock or
  HTTP client APIs in the Windows namespace.
- `shlwapi.dll`, `comctl32.dll`, `comdlg32.dll`, `setupapi.dll`, `crypt32.dll`
  — no shell helpers, common controls, common dialogs, device installation or
  certificate APIs.
- `d3d9.dll`, `d3d11.dll`, `d3d12.dll`, `dxgi.dll`, `opengl32.dll`,
  `vulkan-1.dll` — no Direct3D, OpenGL or Vulkan path. DXVK/vkd3d cannot be
  considered before TigerOS exposes a Vulkan implementation.
- `winmm.dll`, `xaudio2_*.dll`, `dsound.dll` — no Windows audio API surface.

### Kernel32 beyond the fixture scope

No threads (`CreateThread`), no process creation (`CreateProcessA/W`), no
synchronization (`CreateEvent`, `WaitForSingleObject`, mutexes, critical
sections, semaphores), no console input events, no `FindFirstFile`/
`FindNextFile`, no file mapping, no named pipes, no `MulDiv`, no
`GetSystemInfo`/`GetVersion`/`GetACP`, no job objects, no registry HKLM.

### USER32/GDI32 beyond the fixture scope

No child controls, menus, dialogs (only `MessageBox`), hooks, timers,
`SetWindowLong`/`GetWindowLong`, clipboard, drag-and-drop, caret, cursor
management, scroll bars, `WM_NOTIFY`/`WM_COMMAND` routing, fonts
(`CreateFontIndirect`, `GetTextMetrics`), pens, bitmaps/DIB sections, clipping,
regions, printing or `GetOpenFileName`.

### System integration

- `.exe` is routed by Tiger Terminal; the Tiger Files association is
  compile-checked but not driven by the gate.
- Drive letters: only `C:` exists, mapped into the sandbox. No other drives,
  UNC, or removable-media mapping.
- Installers: no MSI, no setup engine, no registry HKLM, no services.
- Persistent application data: per-user sandbox and HKCU file only.
- Window integration: one native TigerGlass client window per Windows window;
  no menus/dialogs/child HWND translation yet.

## 4. Real-application evidence

Only one third-party application has been probed: the unchanged MIT-licensed
`wesmar/notepad` x64 build. The gate records that it parses and then stops at:

```
tigerwin: /opt/tigerwin/notepad-x64.exe: unresolved import KERNEL32.dll!MulDiv
```

That is a loader diagnosis, not application compatibility. 7-Zip, PuTTY,
Notepad++, installers and games have not been executed; no claim is made about
them. The fixture binaries (`hello`, `args`, `file`, `dlltest`, `reloc`,
`registry`, `gui`, `tls`, malformed images) are first-party test images, not
evidence of third-party compatibility. `tls.exe` is the first fixture that
exercises Windows runtime state (TEB/PEB, GS, TLS callbacks) rather than only
the API thunk surface.

## 5. Security posture (as implemented)

- PE code is an unprivileged Ring 3 process; the kernel has no Windows hooks.
- Image parsing and IAT writes are bounds checked; images capped at 512 MiB,
  96 sections, bounded import scans.
- No W+X page is created; headers become read-only; sections receive the union
  of their page protections.
- Windows paths are confined to `/home/tiger/.tigerwin/C`; `..` and UNC are
  denied. Registry is HKCU-only and bounded.
- Typed handles reject invalid values. A PE page fault kills only the Windows
  process (`crash.exe` evidence).
- `SET_GS_BASE` accepts only zero or a 16-byte-aligned user-half address; the
  kernel restores/clears the real GS base per task, and a PE cannot point it at
  kernel memory.
- No Authenticode verification and no syscall sandbox beyond the ordinary
  TigerOS process boundary; treat downloaded executables accordingly.

## 6. Ordered roadmap and acceptance criteria

The next milestone is not a pile of success stubs. Each step needs a genuine
PE fixture or a real third-party binary plus gate evidence.

1. **Runtime foundations: TEB/PEB, GS base, TLS. DONE (Phase 41).**
   `tls.exe` runs its attach callback, receives the non-zero template, mutates
   its `__declspec(thread)` value through real `gs:[0x58]` accesses and exits
   0; the full gate is 48/48 with no regressions. Remaining for this area: TLS
   blocks for new threads and dynamic TLS once `CreateThread` exists.
2. **CRT startup: MSVCRT/UCRT subset. NEXT.**
   `__getmainargs`, `_initterm`, `malloc/free`, stdio, `exit`, `_errno`,
   `_beginthreadex` once threads exist. Acceptance: an unmodified
   CRT-linked MinGW console Hello World and a second CRT flavour.
3. **Threads, synchronization and process creation.**
   `CreateThread`, TLS per thread, events/mutexes/critical sections,
   `WaitForSingleObject`, `CreateProcessW`. Acceptance: multi-threaded fixture
   with a race-free counter and a child-process launch.
4. **Filesystem and registry breadth.**
   `FindFirstFileW`/`FindNextFileW`, sharing/access semantics, HKLM read-only,
   resources (icons/version), then installer-safe temp paths.
5. **USER32/GDI32 breadth.**
   Child controls, menus, common dialogs, timers, clipboard, fonts and text
   metrics, pens/bitmaps/DIBs. Acceptance: a real portable GUI utility
   (7-Zip File Manager or PuTTY) drives its own controls, not a fixture.
6. **Networking.**
   Winsock `ws2_32` plus `wininet`/`winhttp` over the TigerOS network stack.
   Acceptance: PuTTY connects to a local test SSH endpoint; HTTP fetch through
   `winhttp` returns real bytes.
7. **COM/OLE and shell integration.**
   `CoInitializeEx`, class factories, IDispatch/BSTR/VARIANT, shell menus and
   drag-and-drop; file associations driven through Tiger Files.
8. **Graphics and audio.**
   OpenGL/D3D only after a native GPU/Vulkan path exists; DXVK/vkd3d are
   downstream of that, never faked. Audio through the native TigerOS mixer.

## 7. Immediate cleanup items

- Remove the duplicate `advapi32.dll!RegOpenKeyExW` entry.
- Add `MulDiv` with exact Windows semantics (64-bit intermediate, round-half-up
  away from zero, `-1`/`0` error cases) once a fixture or the Notepad probe can
  verify it; it is only one of Notepad's missing imports, so it is not a
  compatibility milestone by itself.
- Keep `docs/TIGERWIN_COMPATIBILITY.md` as the detailed matrix and this file as
  the audit/roadmap; update both with run identifiers whenever the gate runs.

## 8. Reproduction and file map

```sh
cargo xtask tigerwin --tcg --mem 512
```

- `userland/programs/tigerwin.c` — loader, thunks, GUI/registry/filesystem.
- `xtask/src/tigerwin.rs` — acceptance gate and QMP-driven GUI checks.
- `userland/tests/tigerwin/` — PE fixtures, sources, hashes, third-party notice.
- `docs/TIGERWIN.md` — architecture narrative.
- `docs/TIGERWIN_COMPATIBILITY.md` — detailed status matrix.
- `build/tigerwin/` — serial log and screenshots from the last run.

No statement in this document asserts that an arbitrary Windows application
runs. The evidence remains the pinned binaries and the gate output.
