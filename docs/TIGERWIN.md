# TigerWin: Windows x64 PE execution

TigerWin is a userspace Windows executable compatibility subsystem. The real
PE32+ image is mapped and executed by an ordinary TigerOS Ring 3 process; it is
not translated to ELF, recompiled, run by Wine, or executed on the host.

## Architecture

```
Tiger Terminal / Files (explicit launch request)
        |
        v
/bin/tigerwin.elf  (native TigerOS ELF, userspace)
  PE parser and bounds checks
  image mapping at the PE ImageBase
  base relocations
  import/export resolution and DLL loading
  W^X section protection
  Windows x64 ABI thunks
        |
        v
Windows x64 PE entry point (Ring 3, same process)
```

The kernel is unchanged. TigerWin uses the existing `mmap`, `mprotect`,
filesystem, process and scheduler interfaces. PE machine code, the runtime and
the compatibility thunks all share one address space (the Windows process); a
PE cannot reach kernel memory or another process's address space.

The loader performs these steps before entering the image:

1. Read the complete file into userspace and validate DOS `MZ`, `e_lfanew`, the
   `PE\0\0` signature, machine `0x8664`, PE32+ optional header, section table,
   image size and header size.
2. Reject non-console executables, malformed sections, overlapping sections,
   raw data outside the file, zero/oversized images, unaligned images/sections,
   W+X sections, malformed directories and unsupported TLS directories.
3. Reserve the PE `ImageBase` with `MAP_FIXED` anonymous read/write memory.
4. The anonymous mapping is zero-filled by the kernel; copy raw section data
   and leave BSS tails zero, so no host/process data can leak into the image.
5. Apply `IMAGE_REL_BASED_DIR64` and `IMAGE_REL_BASED_HIGHLOW` relocations.
   Unsupported types and out-of-image targets are fatal.
6. Resolve imports by name (and PE DLL exports by ordinal). Built-in
   KERNEL32/NTDLL/SHELL32 thunks are used for supported APIs; real PE DLLs are
   mapped recursively, their exports resolved, and `DllMain(DLL_PROCESS_ATTACH)`
   called once before the dependent image runs.
7. Give every section the union of its page protections and make headers
   read-only. Writable executable memory is never created; executables are
   W^X at all times except the initial read/write mapping before protection.
8. Call the PE entry point using the Windows x64 ABI.

The runtime runs with the same TigerOS scheduler, filesystem, page allocator and
hardware drivers as every other userspace program.

## Windows x64 ABI

Every Win32 thunk and the PE entry call is declared `__attribute__((ms_abi))`.
Clang emits the Microsoft x64 ABI for those calls: RCX/RDX/R8/R9 arguments,
the 32-byte shadow space, 16-byte stack alignment at call boundaries, and the
Microsoft non-volatile register set. The loaded PE calls its imports through
the normal Windows IAT; those entries point at the ms_abi thunks.

UTF-16 strings are passed as 16-bit units. `WriteConsoleW` converts UTF-16
(including surrogate pairs) to UTF-8 for a TigerOS console pipe; `WriteFile`
remains byte-oriented, as it is on Windows.

### Deliberate limitations

TigerWin does **not** claim a Windows TEB/PEB, GS-based TLS, SEH/unwinding,
APCs, fibers, or a real Windows loader lock. An image with a TLS data directory
is rejected with an explicit diagnostic rather than running with an invalid TEB
or fake TLS. C++ exceptions / `__try` / stack unwinding from PE code are not
supported and must not be described as working. Ordinary custom-entry console
programs that do not depend on those facilities are the supported target.

## Compatibility matrix

Legend: **yes** = implemented and exercised by the acceptance fixture;
**partial** = implemented with explicit limitations; **no** = rejected or not
implemented.

| Area | Status | Notes |
| --- | --- | --- |
| PE32+ AMD64 validation | yes | DOS/NT/optional/section bounds, machine 0x8664 |
| Section mapping, BSS, W^X | yes | page-aligned sections; W+X rejected |
| DIR64 / HIGHLOW relocations | yes | altered image base fixture |
| PE import table by name | yes | KERNEL32, SHELL32; genuine PE DLL |
| PE export table by name | yes | `helper.dll` exports |
| PE export by ordinal | partial | PE export ordinals; built-in ordinal imports not implemented |
| DLL `DllMain(DLL_PROCESS_ATTACH)` | yes | called once before dependents |
| Forwarded exports / delay-load | no | rejected with a diagnostic |
| TLS directory | no | rejected rather than faked |
| SEH / unwind | no | unsupported; do not claim compatibility |
| Console std handles and byte I/O | yes | stdin/stdout/stderr |
| `WriteConsoleW` UTF-16 | yes | surrogate-aware conversion to UTF-8 |
| `CreateFileW`, `ReadFile`, `WriteFile`, `CloseHandle` | yes | `C:\` maps into the TigerOS VFS |
| File attributes, size, seek, delete, mkdir | yes | basic Win32 semantics |
| HeapAlloc/HeapFree/ReAlloc | yes | backed by the TigerOS C heap |
| VirtualAlloc/Free/Protect | partial | W^X enforced; protections are a subset |
| ExitProcess / exit status | yes | status reaches Terminal |
| CommandLineToArgvW / GetCommandLineW | yes | UTF-16 fixture |
| GetEnvironmentVariableW / environment block | yes | inherits Terminal environment |
| Process/thread IDs, Sleep, tick counters | yes | translated to TigerOS values |
| Real DLL loading/initialization | yes | one PE DLL fixture |
| USER32 / GDI32 / windows | no | GUI subsystem rejected |
| MSVCRT / UCRT / full CRT startup | no | not yet; custom entry only |
| COM/OLE, registry, sockets, .NET | no | future milestones |
| 32-bit / WoW64 | no | PE32 (not PE32+) rejected |
| Windows kernel drivers / anti-cheat | no | never supported as user-mode images |

This is a narrow console compatibility layer, not a claim that arbitrary Windows
programs run. Do not describe a Windows application as compatible until it has
been executed and its behavior checked.

## User experience

The Terminal now recognizes an explicitly named `.exe`:

```
/opt/tigerwin/hello.exe
```

The Terminal routes that explicit request to `/bin/tigerwin.elf`; it does not
execute a PE because it was merely downloaded or opened. Malformed images,
missing DLLs and unresolved APIs are reported by the runtime with the image or
DLL name. Tiger Files double-click association is a later UI milestone and is
not implemented by this phase.

## Fixtures and acceptance

`userland/tests/tigerwin` contains the exact MinGW-w64-produced PE bytes and
their sources. `SHA256SUMS` and `xtask/src/tigerwin.rs` pin every byte used by
the gate.

Run the gate with:

```
cargo xtask tigerwin --tcg --mem 512
```

It boots a labelled 512 MiB test image with the fixtures at `/opt/tigerwin`,
executes them through Tiger Terminal, and checks the serial log. The image is a
test fixture, not the 128 MiB Desktop product image.

The current gate reports 32 checks. It covers:

- minimal console `hello.exe` printing `Hello from Windows EXE on TigerOS` and
  exiting 0;
- UTF-16 argument/environment fixture (`args.exe`) and exit status 7;
- `CreateFileW`/`WriteFile`/`ReadFile`, heap and `VirtualAlloc` (`file.exe`);
- a real PE DLL export and `DllMain` (`dlltest.exe` + `helper.dll`);
- a relocated image loaded at `0x150000000` (`reloc.exe`);
- missing DLL and malformed/truncated PE diagnostics;
- writable-executable, overlapping-section, invalid-import and unsupported
  relocation rejection;
- a PE page fault contained to its process while the desktop survives;
- two separate Windows process launches;
- an explicit `.exe` Terminal association;
- the ordinary native ELF path in the same Terminal.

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
- `ExitProcess` and natural process faults terminate only the Windows process;
  the existing TigerOS fault containment and frame cleanup remain in force.
- `.exe` files are never auto-executed by association or download; the user (or
  a test) must explicitly name them.

TIG-SEC-002 and unrestricted SMP remain out of scope for this phase.

## Next milestones

1. MSVCRT/UCRT console startup and a conventional CRT-linked Hello World.
2. More KERNEL32: console input events, environment blocks, file sharing and
   error-code fidelity.
3. TLS/TEB implementation designed around a real Windows-compatible structure,
   or continued explicit rejection.
4. USER32/GDI32 window and message mapping onto TigerGlass; MessageBox first.
5. Files `.exe` association and a clear launch diagnostic UI.
6. Registry, COM, Winsock and a larger compatibility catalogue.

Each is a separate milestone with its own fixtures. No broad application or
gaming compatibility claim follows from the console slice.
