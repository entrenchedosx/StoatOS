# Dynamic linking (TigerOS 3.0 phase 2)

Status: **GUEST-VERIFIED** for the capabilities listed under "What is verified". The design differs from a classic
`PT_INTERP` interpreter; read "What this is not" before relying on it.

## Design

TigerOS has no `ld.so` image. The ELF64 dynamic linker is part of the C library (`userland/libc/src/dlfcn.c`) and runs
inside the process:

1. The kernel loads a dynamically linked **executable** exactly as it loads a static one (ET_EXEC at `0x400000`). The
   only kernel change is that `crates/tiger-elf` now accepts a `PT_DYNAMIC` segment, which is plain data inside a writable
   LOAD segment. `PT_INTERP` is still refused: the kernel never launches an interpreter.
2. `__tiger_start` calls `__tiger_dl_init_main` before any constructor. It reads the executable's own `_DYNAMIC`, loads
   every `DT_NEEDED` library recursively, relocates the executable (`GLOB_DAT`, `JUMP_SLOT`, `COPY`), then runs library
   constructors dependencies-first.
3. `dlopen`/`dlsym`/`dlclose`/`dlerror` use the same loader afterwards.
4. `exit()` runs library destructors after the executable's own (`__tiger_dl_fini`).

Shared objects are mapped read-write, relocated, then each segment is switched to its final protection with
`mprotect`; `PT_GNU_RELRO` becomes read-only. No mapping is ever writable and executable.

### Build

`cargo xtask cbuild` builds:

* `userland/dynlibs/<name>.c` → `build/c/lib/lib<name>.so` (`-fPIC`, `-ftls-model=global-dynamic`, `lld -shared
  --hash-style=sysv -z separate-code -z max-page-size=4096`). `// tiger-needs: libother.so` records a dependency.
* `userland/dynprograms/<name>.c` → dynamic executable `c-<name>`. `// tiger-link: libdemo.so ...` lists the libraries it is
  linked against. The whole C library is linked (`--whole-archive`) and exported through `.dynsym` (`--export-dynamic`) so a
  shared object resolves its libc references against the executable; there is no separate `libc.so`.
* `libc.so`, `libm.so`, `libdl.so`, `libpthread.so`, `librt.so`, `libgcc_s.so`, `libc++.so` are *builtin names*: a
  `DT_NEEDED` entry with one of them is satisfied by the executable and never searched for. (An empty `libdl.so` stub is
  linked into every dynamic executable so the linker emits a dynamic section even when no real library is needed.)

`cargo xtask elf-inspect --path <file>` reports type, interpreter, needed libraries, relocation histogram (each marked
supported or UNSUPPORTED), TLS model and every reason the file would be refused.

### Supported relocations

`R_X86_64_RELATIVE`, `R_X86_64_64`, `R_X86_64_GLOB_DAT`, `R_X86_64_JUMP_SLOT`, `R_X86_64_COPY` (executable only),
`R_X86_64_DTPMOD64`, `R_X86_64_DTPOFF64`, `R_X86_64_NONE`. Everything else is rejected by name and number: `TPOFF64`
(initial-exec TLS in a shared object), `IRELATIVE`/IFUNC, `DT_REL`, `DT_RELR`, text relocations.

### Shared-library TLS

General-dynamic TLS through `__tls_get_addr`: each thread lazily allocates a block per module from the module's `PT_TLS`
template. Module ids are never reused (limit 32), so a thread's stale block can never alias a newer library. Blocks are
not freed when a thread exits (a bounded leak per thread and module); the executable's own TLS is the kernel's static
initial-exec block and is unchanged.

## Security rules enforced by the loader

* Search path is `/lib` and `/usr/lib` only. A name with a `/` must be absolute and start with one of them; user processes
  cannot write there (the VFS write policy allows only `/home` and `/tmp`). `.`/`..`/empty path components and relative
  paths are refused.
* Regular files only, at most 64 MiB, at most 24 program headers, at most 8 LOAD segments, 48 loaded objects, dependency
  depth 8, 16 `DT_NEEDED` per object.
* Every segment must be readable, never W+X, congruent with its file offset and non-overlapping (no page shared between
  segments); `vaddr + memsz` is checked against a 64 MiB object limit with overflow-safe arithmetic.
* Every dynamic table (`DT_STRTAB`, `DT_SYMTAB`, `DT_HASH`, `DT_RELA`, `DT_JMPREL`, init/fini arrays) must lie inside the
  object; hash chains are bounded; symbol indexes and name offsets are checked; every relocation offset must lie inside the
  object. `PT_INTERP` and an executable stack are refused.
* A failed load unwinds completely: dependencies loaded on the way are released and the mapping is unmapped.

## What is verified in the guest

`cargo xtask firefox-runtime` boots QEMU and runs `c-dyntest` (`userland/dynprograms/dyntest.c`), a dynamic executable
linked against `libdemo.so` and `libdemo2.so` (which itself needs `libdemo.so`):

* functions, data (a COPY relocation), constructors, callbacks into the executable, libc calls resolved from the
  executable, a dependency chain;
* shared-library TLS in the main thread and in a new `pthread`;
* `dlopen` by bare name and by `/lib/...` path, `dlsym`, reference counting, `dlclose` running the destructor exactly at
  the last close, re-open after unload, `dlopen(NULL)`, `RTLD_DEFAULT`, stale-handle rejection;
* refusal of: a missing file, a valid library in `/tmp`, a relative path, `/lib/../tmp`, an undefined symbol, a truncated
  file, bad magic, `ET_EXEC`, a W+X segment, a relocation offset outside the object, an out-of-range symbol index and an
  unsupported relocation type — the last seven are one-field byte mutations of a working library, so each defect is
  isolated; `dlopen` still works afterwards.

## What this is not (NOT IMPLEMENTED / PARTIAL)

* **No `PT_INTERP` interpreter and no `/lib/ld-tigeros.so`.** Dynamic executables must be linked with
  `cargo xtask`'s dynamic link mode; a stock dynamic ELF from another system will not load.
* `RTLD_LOCAL` is treated like `RTLD_GLOBAL`; every loaded object joins one global scope (executable first, then load
  order). Symbol interposition therefore follows load order. Binding is always immediate; `RTLD_LAZY` is accepted and
  ignored. `dlsym(RTLD_NEXT)`, TLS symbols and IFUNC are refused.
* `DT_GNU_HASH`-only objects are refused (link with `--hash-style=sysv`). Symbol versioning is ignored.
* No `dl_iterate_phdr`, no `dladdr`, no `DT_RPATH`/`RUNPATH`/`LD_LIBRARY_PATH` (deliberately: no environment-controlled
  search path).
* Libraries are not shared between processes (each `mmap` is private); there is no page-cache sharing of library text.
* A library is not unloaded while another loaded object depends on it (reference counted), but a pointer into an unloaded
  library is the caller's responsibility, as everywhere.
