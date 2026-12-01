# StoatOS LLVM/Clang toolchain

StoatOS uses a patched LLVM/Clang so `x86_64-unknown-stoatos` is a real target,
not a wrapper around `x86_64-unknown-none-elf` and not a disguised Linux target.

## Pinned source

- LLVM release: `22.1.8`
- Commit: `ca7933e47d3a3451d81e72ac174dcb5aa28b59d1`
- Source checkout (ignored): `build/ext/llvm-runtimes`
- Build directory (ignored): `build/llvm-build`

The runtime sources used by `libcxx.a` come from the same commit. The checkout is
a sparse, shallow, blob-filtered clone of `llvm/llvm-project`; expand it with:

    git -C build/ext/llvm-runtimes sparse-checkout add llvm clang cmake third-party

Add `lld` as well if `cargo xtask toolchain-build` should build the linker from
the same pinned revision; without its sources the command builds clang only and
uses an existing `ld.lld` on the host.

Apply the target patch after checking out the pinned commit:

    git -C build/ext/llvm-runtimes apply \
      ../../toolchain/llvm/0001-stoatos-target.patch

## Target implementation

`0001-stoatos-target.patch` changes:

- `llvm/include/llvm/TargetParser/Triple.h`: adds `Triple::StoatOS`, updates
  `LastOSType`, and adds `isOSStoatOS()`.
- `llvm/lib/TargetParser/Triple.cpp`: parses/normalizes `stoatos` and reports the
  OS name. The existing x86-64 default-format rule selects ELF.
- `clang/lib/Basic/Targets/OSTargets.h`: adds `StoatOSTargetInfo`, defining
  `__StoatOS__=1`, `__unix__`, `_REENTRANT` for POSIX threads and `__FLOAT128__`
  where x86-64 supports it. It deliberately does not define `__linux__` or
  `__FreeBSD__`.
- `clang/lib/Basic/Targets.cpp`: selects `StoatOSTargetInfo<X86_64TargetInfo>`.
- `clang/lib/Driver/Driver.cpp`: selects the `StoatOS` toolchain.
- `clang/lib/Driver/ToolChains/Gnu.h` / `Gnu.cpp`: defines `StoatOS :
  Generic_ELF` with its own anchor and `buildLinker()` using the GNU tools'
  `Linker` directly, because there is no host gcc driver to delegate to. This
  keeps host Linux driver behaviour out of a StoatOS link while preserving the
  ELF sysroot and `ld.lld` path.

The target keeps the System V x86-64 ABI, ELF object format, DWARF exception
metadata, TLS, PIE-capable code generation and the normal C++ RTTI/exception
lowering. The StoatOS runtime libraries are supplied through the project's
`libc.a`, `libcxx.a`, `crt0.o` and linker flags; no host `libc` is linked by the
project build.

## Build on Windows (the pinned host used for this work)

The source and CMake configuration are ordinary LLVM. The checked-in helper
scripts under `build/` were used for the reproducible local build:

    call vcvars64.bat
    cmake -S build/ext/llvm-runtimes/llvm -B build/llvm-build -G Ninja \
      -DCMAKE_BUILD_TYPE=Release -DLLVM_ENABLE_PROJECTS="clang;lld" \
      -DLLVM_TARGETS_TO_BUILD=X86 -DLLVM_ENABLE_ASSERTIONS=OFF \
      -DLLVM_INCLUDE_TESTS=OFF -DLLVM_INCLUDE_BENCHMARKS=OFF \
      -DLLVM_INCLUDE_EXAMPLES=OFF -DLLVM_INCLUDE_DOCS=OFF \
      -DCLANG_ENABLE_STATIC_ANALYZER=OFF -DLLVM_ENABLE_DIA_SDK=OFF
    cmake --build build/llvm-build --target clang lld -- -j 8

The patched compiler is `build/llvm-build/bin/clang.exe`. It is intentionally
outside tracked source and must not be added to the base initramfs.

## Verification

    cargo xtask firefox-target

Checks the triple, `__StoatOS__` and absence of host-OS macros, C ELF output,
C++ exception/RTTI compilation, `.eh_frame`/`.gcc_except_table`, the native Rust
spec, and Mozilla's `config.sub`/mozbuild target tables. A green run is
`CONFIGURED`/host-verified only; `cargo xtask firefox-runtime` remains the guest
execution gate.
