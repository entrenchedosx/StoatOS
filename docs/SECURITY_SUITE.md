# The security tool collection

TigerOS ships two security tools in the Security edition (ENT and YARA) and the
package repository carries a wider, installable set. `cargo xtask secsuite`
builds ten genuine upstream tools, signs each as its own `.tapp`, generates the
signed repository index for the set, and proves all of it in a guest.

```text
cargo xtask secsuite --tcg --mem 512      # build, package, install, run, reboot, uninstall
cargo xtask secsuite --build-only         # build and index only
```

The guest runs `install help` (which must list the ten), installs each package by
name from the signed index, runs it on a controlled fixture, reboots, checks the
tools are still installed and run again, and uninstalls them. Verified
30 November 2026: **62 checks, 0 failed** over two boots
(`docs/VALIDATION.md`).

## What each tool answers

| Package | Upstream | Version | Category | Question it answers |
| --- | --- | --- | --- | --- |
| `ssdeep` | [ssdeep-project/ssdeep](https://github.com/ssdeep-project/ssdeep) | 2.13 | Malware Analysis | "Is this file related to that one?" Context-triggered piecewise hashes and edit-distance matching survive repacking and small edits, unlike a whole-file SHA-256. |
| `foremost` | [korczis/foremost](https://github.com/korczis/foremost) | 1.5.7 | Forensics | "What was on this disk before the directory was lost?" Carves files by header, footer and maximum size. |
| `pngcheck` | [pnggroup/pngcheck](https://github.com/pnggroup/pngcheck) | 3.0.3 | Forensics | "Exactly which PNG chunk is broken?" Validates every chunk length, field, CRC and zlib stream, and names the failure. |
| `argon2` | [P-H-C/phc-winner-argon2](https://github.com/P-H-C/phc-winner-argon2) | 20190702 | Cryptography | "Is this stored password hash sound, and what does it verify against?" Derives and verifies Argon2i/d/id. |
| `xorsearch` | [Didier Stevens](https://blog.didierstevens.com/programs/xorsearch/) | 1.11.4 | Malware Analysis | "What is this dropper hiding?" Brute-forces XOR, ROL, ROT, SHIFT and ADD keys to find a string or an embedded PE file. |
| `xxhsum` | [Cyan4973/xxHash](https://github.com/Cyan4973/xxHash) | 0.8.2 | Integrity | "Did any byte of this large set change?" Computes and verifies fast XXH32/XXH64/XXH3 digests for triage and manifests. |
| `jhead` | [Matthias-Wandel/jhead](https://github.com/Matthias-Wandel/jhead) | 3.08 | Forensics | "What did the camera record?" Reads JPEG EXIF/IPTC/GPS: make, model, capture time, orientation, exposure and comments, even after re-encoding. |
| `rhash` | [rhash/RHash](https://github.com/rhash/RHash) | 1.4.5 | Integrity | "Does this artefact match its manifest?" Computes MD5, SHA-1/2/3, BLAKE2, CRC32 and others, and verifies hash files against the files they name. |
| `dump-pe` | [trailofbits/pe-parse](https://github.com/trailofbits/pe-parse) | 2.1.1 | Malware Analysis | "What is inside this Windows executable?" Parses PE32/PE32+, section table, imports, exports, relocations and entry-point bytes. |
| `cstool` | [capstone-engine/capstone](https://github.com/capstone-engine/capstone) | 5.0.3 | Malware Analysis | "What does this shellcode do?" Disassembles x86/x86-64 bytes into mnemonics and operands with Capstone. |

The existing `ent` (entropy/statistics) and `yara` (rule matching) complete the
set. Each package has no capabilities, no dependencies and runs as an ordinary
Ring 3 process with the same permissions as any other installed application.

## Where the sources come from

`xtask/src/secsuite.rs` pins every archive by URL and SHA-256. A download is
hashed before it is extracted; a mismatch removes it and stops the build. The trees live under `build/ext/secsuite/` and are not committed, except XORSearch:
its release is a ZIP with no stable checksum and one C file inside, so
`userland/ports/xorsearch/` keeps that file and its rule set byte for byte, with
their SHA-256 values in its README. The EXIF fixture used to exercise `jhead` is
`xtask/fixtures/security/exif.jpg`, a 2x2 JPEG generated with Pillow and given a
controlled IFD0 (Make `TigerOS`, Model `ForensicCam`, DateTime `2024:01:02
03:04:05`); it contains no camera or network data.

foremost is pinned to commit `9b2ccf2…` rather than the moving `master` branch,
so its archive checksum keeps its meaning.

## Build-time adaptations

No source file in the archive is edited for TigerOS except one redundant
declaration:

* `foremost` declares `extern int errno;` in `api.c`. This C library's errno is
  thread-local (the kernel gives each thread a TLS block), and a non-thread-local
  redeclaration is a compile error. The declaration adds nothing — the definition
  and every use stay — so the copy compiled here omits that line. The change is
  made in `build/secsuite/foremost/api.c`, not in the archive.
* `ssdeep` ships `sample.c`, a demonstration of the library with its own `main`.
  It is not part of the command-line tool and is not compiled. On a freestanding
  C++ target Clang mangles `main` like any other function, so the real entry
  point (`main.cpp`) is compiled with a small forced-include header that
  declares `main` with C linkage first. The source line is untouched; without
  that declaration the startup code's call to `main` would not resolve.
* `ssdeep` and `pngcheck` include POSIX headers only under platform switches their
  build systems set. The TigerOS build force-includes `<dirent.h>` (ssdeep) and
  `<unistd.h>` (pngcheck, XORSearch) and passes `VERSION` as a definition.
* `foremost` is compiled with `-fcommon`: a header defines its globals, which is
  the pre-C99 convention upstream uses.
* `argon2` is compiled with `ARGON2_NO_THREADS`: the reference CLI is single-lane
  here. The KDF itself is unchanged and produces the standard encoded hash.
* `jhead`'s `myglob.c` is Windows-only and is not compiled on this target; the
  portable `paths.c` directory handling is used instead.
* `pe-parse` compiles `unicode_winapi.cpp` only on Windows in upstream's CMake
  build, so it is excluded here. Its `PEPARSE_VERSION` macro is normally written
  by CMake from the archive's `VERSION` file and is supplied as a definition.
  `dump-pe`'s `main` is declared with C linkage before its definition for the
  same freestanding-C++ reason as ssdeep.
* `cstool` builds only the X86 backend (`CAPSTONE_HAS_X86`) and links the system
  allocator (`CAPSTONE_USE_SYS_DYN_MEM`); this is an x86-64 system, so the CLI
  advertises x16/x32/x64 and does not claim ARM, MIPS or other decoders.
* `xxhsum` does not build the optional x86 dispatch object: the target is one
  fixed x86-64 ABI, so there is no runtime CPU selection to make.

## Limits, stated plainly

* **No raw block devices.** `foremost` can read an image file or a regular
  file; Ring 3 has no deterministic block-device interface yet, so carving a
  live disk is not possible. Produce an image first.
* **`dcfldd` was deliberately not added.** Its core imaging and hashing work,
  but its advertised `hashlog:=COMMAND`, `verifylog:=COMMAND` and
  `output:=COMMAND` modes call `popen`; this system has no POSIX shell, so those
  modes would either fail or have to be removed. Shipping a version that
  silently lacks advertised features was worse than leaving it out. `rhash`
  and `xxhsum` cover digest and manifest auditing; `foremost` covers carving.
* **No in-OS download.** The packages are staged into the image (or fetched on
  the host with `cargo xtask get`) until the HTTPS fetch path lands. `pkg update`
  verifies the index the system has; it does not fetch a new one.
* **Argon2 is single-lane** in this build. Salts, parameters and the encoded
  format are standard, so a hash produced here verifies anywhere.
* These tools analyse files the user supplies. None of them claims to detect
  malware by itself, and a clean result from any of them is not a safety verdict.

## Library surface added for these ports

The ports needed six ordinary POSIX/BSD entry points that the C library did not
have. They are real implementations, not stubs:

| Interface | Notes |
| --- | --- |
| `realpath` | Lexical canonicalisation (no symlinks exist) plus an existence check. On failure the caller's buffer still receives the canonical path; foremost relies on that for an output directory it is about to create. `NULL` result allocates. |
| `getopt_long`, `getopt_long_only` | GNU-style long options, unique prefixes, `--name=value`, optional arguments. |
| `ftello`, `fseeko` | The 64-bit spellings of `ftell`/`fseek` on this LP64 target. |
| `S_ISBLK`, `S_ISSOCK`, BSD `u_int*_t` | Standard type and stat macros so portable forensic code compiles; they correctly report false here. |
| `mktemp` | Reserves a unique name with `mkstemp`'s `O_EXCL` check, then releases it; jhead calls it only to obtain a temporary thumbnail name. The check-then-use race is inherent to `mktemp`, so callers that can use `mkstemp` should do so. |
| `sys/param.h` | BSD `MIN`/`MAX`/`howmany`/`roundup`, `MAXPATHLEN` and the endianness macros portable forensic code expects. |
| 128 MiB single allocation | The allocator raised its per-request ceiling from 16 MiB to 128 MiB. `foremost` reads a 100 MiB chunk by default and does not check the allocation; the kernel already reserved far larger ranges and commits frames on first touch. |

The linker script also starts the thread-local data section on a page boundary.
A writable TLS segment was the first LOAD segment for programs with thread-local
storage, and the loader requires every LOAD segment to be page aligned.

## Verifying a package by hand

```text
install help                     # the ten names, marked ready
install ssdeep
run /home/tiger/Applications/ssdeep/bin/ssdeep /usr/share/security/sample.bin
ssdeep -V                        # 2.13
install rhash
rhash --brief --skip-ok -c /usr/share/security/hashme.sha256   # Everything OK
pkg verify
```

`install help` is the authoritative list of what this system can install right
now: the signed index merged with the `.tapp` files staged in the image. A name
that is not in that list is not installable, whatever a mirror claims.
