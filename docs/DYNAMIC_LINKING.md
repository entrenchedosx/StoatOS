# Dynamic linking (StoatOS 3.0 phase 2)

Status: **GUEST-VERIFIED** for the capabilities listed under "What is verified". The design differs from a classic
`PT_INTERP` interpreter; read "What this is not" before relying on it.

## Design

StoatOS has no `ld.so` image. The ELF64 dynamic linker is part of the C library (`userland/libc/src/dlfcn.c`) and runs
inside the process:

1. The kernel loads a dynamically linked **executable** exactly as it loads a static one (ET_EXEC at `0x400000`). The
   only kernel change is that `crates/stoat-elf` now accepts a `PT_DYNAMIC` segment, which is plain data inside a writable
   LOAD segment. `PT_INTERP` is still refused: the kernel never launches an interpreter.
2. `__stoat_start` calls `__stoat_dl_init_main` before any constructor. It reads the executable's own `_DYNAMIC`, loads
   every `DT_NEEDED` library recursively, relocates the executable (`GLOB_DAT`, `JUMP_SLOT`, `COPY`), then runs library
   constructors dependencies-first.
3. `dlopen`/`dlsym`/`dlclose`/`dlerror` use the same loader afterwards.
4. `exit()` runs library destructors after the executable's own (`__stoat_dl_fini`).

Shared objects are mapped read-write, relocated, then each segment is switched to its final protection with
`mprotect`; `PT_GNU_RELRO` becomes read-only. No mapping is ever writable and executable.

### Build

`cargo xtask cbuild` builds:

* `userland/dynlibs/<name>.c` → `build/c/lib/lib<name>.so` (`-fPIC`, `-ftls-model=global-dynamic`, `lld -shared
  --hash-style=sysv -z separate-code -z max-page-size=4096`). `// stoat-needs: libother.so` records a dependency.
* `userland/dynprograms/<name>.c` → dynamic executable `c-<name>`. `// stoat-link: libdemo.so ...` lists the libraries it is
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

* **No general Linux `ld.so` compatibility.** `/lib/ld-stoatos.so` exists and is a real interpreter, but it accepts the
  subset described below (SysV hash, no symbol versioning, no IFUNC, no `DT_REL`/`DT_RELR`, PT_TLS-free libraries).
* `RTLD_LOCAL` is treated like `RTLD_GLOBAL`; every loaded object joins one global scope (executable first, then load
  order). Symbol interposition therefore follows load order. Binding is always immediate; `RTLD_LAZY` is accepted and
  ignored. `dlsym(RTLD_NEXT)`, TLS symbols and IFUNC are refused.
* `DT_GNU_HASH`-only objects are refused (link with `--hash-style=sysv`). Symbol versioning is ignored.
* No `dl_iterate_phdr`, no `dladdr`, no `DT_RPATH`/`RUNPATH`/`LD_LIBRARY_PATH` (deliberately: no environment-controlled
  search path).
* Libraries are not shared between processes (each `mmap` is private); there is no page-cache sharing of library text.
* A library is not unloaded while another loaded object depends on it (reference counted), but a pointer into an unloaded
  library is the caller's responsibility, as everywhere.

## Phase 25: executable PIE, `PT_INTERP`, shebang scripts

Status: **GUEST-VERIFIED** by `cargo xtask ctest --tcg --mem 1024` (gate `dynamic-elf`,
`userland/programs/dlphase.c`), which starts every case with `fork` + `execve` exactly as a
real launcher would.

### PIE executables

* The kernel accepts `ET_DYN` as an executable only when the image also has `PT_DYNAMIC`: an
  `ET_DYN` file with no dynamic section has no relocation table that could make it position
  independent, so it is `ENOEXEC`. (This is what the Phase 24 malformed-image test caught when
  the type byte alone was changed to `ET_DYN`.)
* A **static PIE** (`ET_DYN` without `PT_INTERP`) gets a kernel-chosen bias: 2 MiB aligned,
  `0x01000000..0x30000000`, from `crate::random::fill` with a counter+TSC fallback. Segments
  are mapped and entered at `bias + p_vaddr`, and every `R_X86_64_RELATIVE` entry is applied by
  the kernel after the parser validates that each one is 8-byte aligned, inside a writable LOAD
  segment and symbol-index zero. Any other relocation requires `PT_INTERP`.
* This randomizes the image base only. The stack, heap, TLS and the interpreter stay at fixed
  addresses, so it is **not** full ASLR and is not claimed as such.
* A **dynamic PIE** (`PT_INTERP`) is not relocated by the kernel at all: the interpreter owns
  every relocation, including the executable's own `RELATIVE`, `GLOB_DAT` and `JUMP_SLOT`
  entries.

### The interpreter

`/lib/ld-stoatos.so` is a static `ET_EXEC` linked at `0x40000000` (`userland/interp/ldstart.S`,
`userland/interp/interp.c`). It is built from the whole C library compiled with `-D__thread=`,
so it keeps no thread-local state and cannot compete with the executable's single static TLS
block for `%fs`. `--gc-sections` keeps the image small; only the loader engine and what it calls
is present.

Policy and handoff:

* `stoat_elf::parse` accepts `PT_INTERP` only when the string is exactly `/lib/ld-stoatos.so`
  (plain absolute components, bounded length). The kernel reads that fixed path from the
  read-only system tree itself; an executable cannot name another interpreter, a relative path,
  `/tmp`, or anything under `/home`. `/lib` is not writable by user processes.
* The kernel maps the executable and the interpreter into a *new* address space, then commits
  only after both parsed, every segment mapped and the stack copied. A failure leaves the
  caller's image, descriptors and memory untouched.
* Auxiliary vector: `AT_PHDR`/`AT_PHENT`/`AT_PHNUM` (omitted when no segment maps the header
  table), `AT_BASE` = 0 (the interpreter is not position independent), `AT_ENTRY` (the
  executable's entry), `AT_EXECFN`, and two private tags: `AT_STOAT_PRELINKED` (the executable
  must not load `DT_NEEDED` again) and `AT_STOAT_LINKER` (a slot the interpreter fills with its
  finalization routine before jumping to `AT_ENTRY`).
* The interpreter calls `__stoat_dl_link_main`: loads the executable's `DT_NEEDED` closure,
  binds the executable first in symbol scope (libraries resolve libc against the executable),
  relocates, runs library constructors dependencies-first, then restores the original stack and
  jumps to `AT_ENTRY`. On failure it writes `ld-stoatos: <reason>` to fd 2 and exits 127; the
  executable never runs. Exit status 127 is therefore distinguishable from the program's own.
* The executable's `exit()` runs its own `fini_array`, then calls the interpreter through
  `AT_STOAT_LINKER`, which runs library destructors newest-first. The interpreter image stays
  mapped for the life of the process, so this call is valid after the handoff.
* `dlopen` is refused in a prelinked process (link the library with `DT_NEEDED` instead), and
  `PT_TLS` in a `DT_NEEDED` library is refused: the process has exactly one static TLS block,
  set up by the kernel from the executable's `PT_TLS`. The executable's own `errno`/TLS works
  normally.

### Shebang scripts

Resolution happens in the filesystem worker (`resolve_program` in `kernel/src/process.rs`),
not in libc, so `execve`, `spawnv` and the kernel's own `spawn_path` all share it:

* A file starting with `#!` is a script. The line is at most 256 bytes; the path must be
  absolute with plain components and at most 200 bytes; the optional single argument is at most
  128 bytes and may not contain control characters. There is no quoting, as in the shebang
  convention.
* The argument vector becomes `[interpreter, argument?, script, argv[1..]]`; environment,
  descriptors, working directory and process identity are the ones `exec` already preserves.
* The interpreter is resolved in turn (it may itself be a PIE or a dynamic executable), with a
  depth limit of 4 and per-path loop detection (`ELOOP`). A missing interpreter, a malformed
  `#!`, a non-ELF non-script file or a loop is `ENOEXEC`/`ENOENT`/`ELOOP` respectively, and the
  caller's image survives.
* `/bin/c-tsh.elf` is a real small interpreter (`userland/programs/tsh.c`), not a test stub:
  comments, blank lines, `echo`, `true`, `false`, `:`, `exit [status]` and a `-x` trace. It does
  not claim variables, pipelines or redirection.

### Verified in the guest

`c-dlphase` checks, all through real `execve` calls: static PIE execution (relative
relocations, exit 7), three loads with distinct random biases, `PT_INTERP` execution of
`c-dynmain` linked against the real `libnative.so` (function calls, global data, BSS, a
constructor and a destructor), fd 3 inherited and close-on-exec fd 4 closed across a dynamic
exec, missing `DT_NEEDED` library reported as exit 127, script execution and `#!interp arg`,
missing interpreter, interpreter loop, malformed shebang, plain text, child crash (SIGSEGV) and
SIGKILL reaped with the right status, `WNOHANG` collection, double reap `ECHILD`, a failed
`execve` leaving the caller's argv/descriptors intact, and six repeated dynamic executions.
