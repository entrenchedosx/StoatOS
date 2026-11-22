# TigerWin Windows x64 fixtures

These are genuine PE32+ console executables and one PE32+ DLL, built on the
host with MinGW-w64 GCC 16.1.0 targeting `x86_64-w64-mingw32`. They are checked
in as the exact bytes TigerWin executes; no fixture is recompiled into a
TigerOS-native ELF and no `WriteFile` response is simulated.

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
gcc -shared ... -Wl,--out-implib,libabsent.dll.a -o absent.dll absent.c
gcc ... missing.c -L. -labsent -lkernel32
rm absent.dll libabsent.dll.a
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

SHA-256 is recorded in `SHA256SUMS` and checked by the `tigerwin` acceptance
gate against the bytes copied into the guest image.
