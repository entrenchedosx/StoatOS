# StoatOS Security: Phase 35

**Purpose:** the first real third-party security tool in StoatOS, the YARA audit that
preceded it, and what the StoatOS Security collection is (and is not) today.
**Assumes:** [PACKAGE_TRUST.md](PACKAGE_TRUST.md) for how packages are signed and
[APPS.md](APPS.md) for the installed-application lifecycle.
> Historical phase record (21 November 2026). Phase 36 superseded the status rows below: YARA now
> runs, the Security Tools window exists and a Security image provisions its packages on first
> boot. Current capability is in [STATUS.md](STATUS.md).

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
| StoatOS C runtime | all of the above exist: `userland/libc/src/setjmp.S`, `strlcpy`/`strlcat` in `string.c`/`misc.c`, `signal.c`, `mman.c`, `pthread.c` |

**Conclusion:** YARA is not blocked by one missing StoatOS runtime dependency; the libc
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
* `cargo xtask ent` compiles the four upstream translation units with the StoatOS C
  toolchain, links a static StoatOS ELF (41 KiB), packages `bin/ent` plus the upstream
  documentation and provenance as a signed `.sapp` (59 KiB), installs it from the package,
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
run /home/stoat/Applications/ent/bin/ent /usr/share/security/sample.bin
```

## 3. The StoatOS Security collection

The collection is a **package profile**, not a second operating system. The same kernel and
the same core image serve Desktop and Security; an edition is the set of packages installed
on top. At this phase the set contained one genuinely working tool (ENT), installed from a signed package into
`/home/stoat/Applications/<id>/` and therefore persists across reboots like any application.

The collection is described by [`packages/security-collection.toml`](../packages/security-collection.toml),
a versioned profile that names, per package, the id, version, category, upstream project, licence,
how it is built and whether a Security image should preinstall it. `cargo xtask ent` reads that
file and refuses to package a tool whose entry does not match the id and version being built, so
the profile cannot claim a build that does not exist. Entries are added only for tools that
really run; `preinstalled` is `false` at this phase. Phase 36 adds a Security image that provisions
its signed packages on first boot.

## 4. Honest status

| Item | Status |
| --- | --- |
| Package signing, trusted publishers, dependency metadata | WORKING (host tests + `cargo xtask apps`) |
| ENT builds from unmodified upstream source | WORKING (`cargo xtask ent --build-only`) |
| ENT install → run → reboot → run → uninstall | **WORKING**: `cargo xtask ent --tcg --mem 512` passes 13/13 (`build/tr35-ent3.log`) |
| ENT is genuine upstream code | Yes: unmodified Fourmilab sources, hashes above; the guest output is the tool's own |
| YARA port | NOT DONE IN PHASE 35; implemented in Phase 36 (`cargo xtask yara`) |
| Security Tools window in StoatGlass | NOT DONE IN PHASE 35; exists in Phase 36 (`security-edition`) |
| Preinstalled Security edition image | NOT DONE IN PHASE 35; Phase 36 provisions it on first boot |
| Privilege model for raw sockets / capture / disk | NOT DONE (TIG-SEC-002 remains open) |
| StoatOS Security = separate kernel or OS | NO: never planned, never implemented |

## 5. Boot budget

Adding ECDSA P-256 verification to StoatPKG grew the saved kernel but not the product
initramfs limit: `cargo xtask bootlimit --tcg` still passes **7/7** at 128 MiB with a
3270 KiB boot ELF, a 2685 KiB product initramfs and a 2768 KiB budget image
(`build/tr35-bootlimit.log`). No budget constant was changed.
