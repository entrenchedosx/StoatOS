# StoatWin Windows x64 fixtures

These are genuine PE32+ console executables and one PE32+ DLL, built on the
host with MinGW-w64 GCC 16.1.0 targeting `x86_64-w64-mingw32`. They are checked
in as the exact bytes StoatWin executes; no fixture is recompiled into a
StoatOS-native ELF and no `WriteFile` response is simulated.

Build commands (from this directory, with MSYS2 MinGW-w64 on `PATH`):

```sh
gcc -Os -nostdlib -fno-stack-protector -fno-asynchronous-unwind-tables \
    -Wl,--gc-sections -Wl,--entry=entry -Wl,--subsystem,console \
    -Wl,--dynamicbase -o hello.exe hello.c -lkernel32
gcc ... args.c -lshell32 -lkernel32
gcc ... file.c -lkernel32
gcc ... reloc.c -lkernel32
gcc ... crash.c -lkernel32
gcc -shared -nostdlib -Os -fno-stack-protector -fno-asynchronous-unwind-tables \
    -Wl,--entry=DllMain -Wl,--subsystem,windows -Wl,--dynamicbase \
    -Wl,--out-implib,libhelper.dll.a -o helper.dll helper.c
gcc ... dlltest.c -L. -lhelper -lkernel32
gcc ... invalid.c -lkernel32
gcc ... registry.c -ladvapi32 -lkernel32
gcc -Os -nostdlib -fno-stack-protector -fno-asynchronous-unwind-tables \
    -Wl,--entry=entry -Wl,--subsystem,console \
    -o threadtls.exe threadtls.c -lkernel32
gcc -Os -nostdlib -fno-stack-protector -fno-asynchronous-unwind-tables \
    -Wl,--entry=entry -Wl,--subsystem,console \
    -o tls.exe tls.c -lkernel32
gcc ... forwardtest.c -L. -lforward -lkernel32
gcc -shared ... -Wl,--out-implib,libabsent.dll.a -o absent.dll absent.c
gcc ... missing.c -L. -labsent -lkernel32
rm absent.dll libabsent.dll.a
gcc -Os -nostdlib -fno-stack-protector -fno-asynchronous-unwind-tables \
    -Wl,--gc-sections -Wl,--entry=entry -Wl,--subsystem,windows \
    -Wl,--dynamicbase -o gui.exe gui.c -luser32 -lgdi32 -lkernel32
```

`bad.exe` is a deliberately truncated copy of `hello.exe`; it exercises the
loader's DOS/PE bounds checks. It is not a valid Windows image.

`missing.exe` imports `absent.dll`; that DLL is built to produce the import
library and deliberately not installed in the guest, so the fixture proves the
loader's missing-module diagnostic rather than succeeding through a fallback.

The `bad-*.exe` images are byte-level mutations of `hello.exe`/`reloc.exe`:
`bad-wx.exe` sets section write+execute, `bad-overlap.exe` points two sections
at the same RVA, `bad-import.exe` moves an import descriptor name outside the
image, and `bad-reloc.exe` changes a relocation entry to unsupported type 15.

SHA-256 is recorded in `SHA256SUMS` and checked by the `stoatwin` acceptance
gate against the bytes copied into the guest image.

`gui.exe` is a genuine GUI-subsystem PE32+ image. It imports USER32 and GDI32,
registers a class, creates a StoatGlass-backed window, paints with GDI text and
brushes, counts real mouse clicks and space presses, and handles `WM_CLOSE`
through `DestroyWindow`/`PostQuitMessage`. It is built with the Windows entry
point `entry` and no Microsoft C runtime.

`forward.dll` is built from `forward.c` and `forward.def`; its `forward_sum`
export is a PE forwarder to `helper.helper_add`. `forwardtest.exe` imports that
forwarder and proves that the loader follows it into a second PE DLL.

`tls.exe` is a genuine PE32+ image with a TLS directory: non-zero template
data, a TLS callback, native `__thread` accesses compiled to `gs:[0x58]`
indexing, and an explicit `gs:[0x30]` TEB-self read. It exits 0 only if the
callback saw the template value, the TLS block matches `&tls_value`, and
mutations persist across calls. It is built without `--gc-sections` so the
`_tls_used` directory is retained.

`threadtls.exe` creates two real Windows threads with `CreateThread`. Each
thread has its own TEB, GS base, TLS slot array and copy of the non-zero
template; the fixture verifies distinct `gs:[0x30]` TEB pointers, distinct
`gs:[0x58]` TLS-array pointers, and distinct TLS values per worker, that the
workers do not affect the main thread, and that the callback sees
`DLL_THREAD_ATTACH`/`DLL_THREAD_DETACH` per worker while the main thread keeps
its `DLL_PROCESS_ATTACH` state; the process-detach callback appends
`proc_detach=1` during `ExitProcess`. It exits 0 only if all checks hold.

`invalid.exe` checks that bogus Windows handles and modules are rejected with
Win32 errors. `registry.exe` creates a value under `HKEY_CURRENT_USER` and
reads it back through `RegOpenKeyExW` in a later process. `notepad-x64.exe` is the unchanged third-party
probe described in `thirdparty/NOTICE.md`; Phase 40 records its precise missing
API and does not claim that it runs.
