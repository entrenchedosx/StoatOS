# TigerOS Security: Phase 35

**Purpose:** the first real third-party security tool in TigerOS, the YARA audit that
preceded it, and what the TigerOS Security collection is (and is not) today.
**Assumes:** [PACKAGE_TRUST.md](PACKAGE_TRUST.md) for how packages are signed and
[APPS.md](APPS.md) for the installed-application lifecycle.
**Superseded in part by Phase 36:** the YARA audit below was implemented as a real
upstream port and the Security collection became an installable edition; see
[SECURITY_PHASE36.md](SECURITY_PHASE36.md).

## 1. YARA audit (the requested first choice)

Upstream inspected: **YARA 4.5.4** (`libyara`), retrieved from
`https://github.com/VirusTotal/yara/archive/refs/tags/v4.5.4.tar.gz` on 21 November 2026.

Measured facts:

| Question | Result |
| --- | --- |
| Size | 66 C translation units, **64,039 lines** in `libyara/` |
| Build system | autoconf/automake (`configure.ac`, `Makefile.am`); the release tarball includes generated lexer/parser C |
| C library surface | `setjmp`/`longjmp` (29/14 uses), `strlcpy`/`strlcat` (36/15), `sigaction` (14), `mmap`/`munmap`, pthreads, stdio, dirent |
| TigerOS C runtime | all of the above exist: `userland/libc/src/setjmp.S`, `strlcpy`/`strlcat` in `string.c`/`misc.c`, `signal.c`, `mman.c`, `pthread.c` |

**Conclusion:** YARA is not blocked by one missing TigerOS runtime dependency; the libc
surface it needs is present. It was **not ported in this phase**: importing a 64,000-line
autotools project, replacing its build system, and validating its compiler, module and
scanning paths is a dedicated porting effort, and a partial import would not be the genuine
engine. No `yara` command exists, and this phase makes no YARA claim.

## 2. The tool that was delivered: ENT

**ENT 1.0**, John "Random" Walker, Fourmilab — public domain. Upstream page
<https://www.fourmilab.ch/random/>, source `random.zip`, dated 28 January 2008.

* Sources live **unmodified** in [`userland/ports/ent`](../userland/ports/ent), with SHA-256
  of every file and the upstream provenance in that directory's `README.md`.
* It computes byte entropy, chi-square distribution, arithmetic mean, the Monte Carlo value
  of pi and the serial correlation coefficient of a file. It is used in malware triage and
  forensics to spot packed, compressed or encrypted content (high entropy) and to test
  random number generators. It is **not** a pattern matcher.
* `cargo xtask ent` compiles the four upstream translation units with the TigerOS C
  toolchain, links a static TigerOS ELF (41 KiB), packages `bin/ent` plus the upstream
  documentation and provenance as a signed `.tapp` (59 KiB), installs it from the package,
  runs the installed copy in Ring 3, powers off, boots again, runs it without reinstalling,
  and uninstalls it.
* The tool requests no capabilities. It reads the file named on its command line; it has no
  raw sockets, packet capture or disk-write access.

Run it:

```text
cargo xtask ent --tcg --mem 512          # build, package, install, run, reboot, run, uninstall
cargo xtask ent --build-only             # just build and package
```

Inside the guest, after installing:

```text
run /home/tiger/Applications/org.tigeros.ent/bin/ent /usr/share/security/sample.bin
```

## 3. The TigerOS Security collection

The collection is a **package profile**, not a second operating system. The same kernel and
the same core image serve Desktop and Security; an edition is the set of packages installed
on top. Today that set contains exactly one genuinely working tool (ENT). There is no
preinstalled-tool mechanism yet: a tool is installed from a signed package into
`/home/tiger/Applications/<id>/` and therefore persists across reboots like any application.

The collection is described by [`packages/security-collection.toml`](../packages/security-collection.toml),
a versioned profile that names, per package, the id, version, category, upstream project, licence,
how it is built and whether a Security image should preinstall it. `cargo xtask ent` reads that
file and refuses to package a tool whose entry does not match the id and version being built, so
the profile cannot claim a build that does not exist. Entries are added only for tools that
really run; `preinstalled` is `false` because provisioned images do not exist yet.

## 4. Honest status

| Item | Status |
| --- | --- |
| Package signing, trusted publishers, dependency metadata | WORKING (host tests + `cargo xtask apps` 57/57 in-guest) |
| ENT builds from unmodified upstream source | WORKING (`cargo xtask ent --build-only`) |
| ENT install → run → reboot → run → uninstall | **WORKING**: `cargo xtask ent --tcg --mem 512` passes 13/13 (`build/tr35-ent3.log`) |
| ENT is genuine upstream code | Yes: unmodified Fourmilab sources, hashes above; the guest output is the tool's own |
| YARA port | NOT DONE (audit above) |
| Security Tools window in TigerGlass | NOT DONE |
| Preinstalled Security edition image | NOT DONE |
| Privilege model for raw sockets / capture / disk | NOT DONE (TIG-SEC-002 remains open) |
| TigerOS Security = separate kernel or OS | NO: never planned, never implemented |

## 5. Boot budget

Adding ECDSA P-256 verification to TigerPKG grew the saved kernel but not the product
initramfs limit: `cargo xtask bootlimit --tcg` still passes **7/7** at 128 MiB with a
3270 KiB boot ELF, a 2685 KiB product initramfs and a 2768 KiB budget image
(`build/tr35-bootlimit.log`). No budget constant was changed.
