# TigerOS Security, Phase 36: an installable edition and a real YARA port

**Purpose:** what TigerOS Security actually is after this phase, which upstream code
runs, and what remains unsupported. Read with [PACKAGE_TRUST.md](PACKAGE_TRUST.md) and
[SECURITY_PHASE35.md](SECURITY_PHASE35.md).

## 1. Two installable configurations

The graphical installer's **Edition** page writes one of two complete installed images:

| | TigerOS Desktop | TigerOS Security |
| --- | --- | --- |
| Kernel source, desktop, drivers, package format | same | same (built with the `security-edition` feature) |
| `/etc/edition` | absent | `security` |
| Signed packages carried by the installed image | none | ENT 1.0, YARA 4.5.4 |
| First boot | nothing to provision | installs those packages through TigerPKG |
| Later boots | — | marker prevents reinstalling anything the user removed |

Both images are built from the same source by `cargo xtask security-edition` (which also
builds the live installer medium). The Security image's kernel is the same kernel with
one compile-time feature, `security-edition`, which adds first-boot provisioning and the
Security Tools window. The Desktop product does not compile that feature, so its boot
payload stays inside the measured 128 MiB budget; the Security image is a larger
application configuration and its acceptance boot uses 1024 MiB.

Both images are built by `cargo xtask security-edition` (which also builds the live
installer medium). The live medium carries both as Limine modules; the installer writes
the selected one byte-for-byte and verifies every sector it wrote. This is one operating
system with two provisioned package profiles, not two kernels or two distributions.

### First-boot provisioning

`kernel/src/provision.rs` runs after package recovery and before the desktop opens. It:

1. reads `/etc/edition` and does nothing unless it says `security`;
2. does nothing if `/home/tiger/.security-provisioned` already exists;
3. reads every `.tapp` in `/usr/share/packages` (carried by the installed image);
4. parses each package, requires its publisher to be in `/etc/trusted-publishers`, and
   installs it with the same `tiger_pkg::install` used by `install` and Tiger Apps;
5. writes the marker on the data disk recording what was installed or refused.

There is no network access in this path and no host-side injection. A package with an
unknown publisher, a bad signature, a broken dependency or a corrupt body is refused and
recorded. Because the marker is on the writable data disk, a fresh data disk provisions
again while an existing installation keeps its state; uninstalling a tool removes it
permanently.

### Signing and trust in this build

The validation image signs ENT and YARA with the published **test publisher** and trusts
only that key. It is a test image and is labelled as one. `build_installer_images_full`
accepts a publisher key; a production edition must be built with a key that never enters
the repository or the guest, and its trust file is derived from that key's public half.
Package signatures prove that a package is the one a trusted publisher signed; they are
**not** a verified boot chain, and the kernel image itself is not signed by this system.

## 2. YARA: genuine upstream code

`userland/ports/yara` contains unmodified **YARA 4.5.4** sources (BSD-3-Clause):
`libyara`'s compiler, lexer/parser and generated grammar, hex grammar, atoms,
Aho-Corasick, regex lexer/parser/VM, arena, scanning engine, file mapping and the
upstream `yara` command-line scanner. `cargo xtask yara` compiles and links them with the
TigerOS C runtime and signs the result as `org.tigeros.yara`.

Two build-time selections are made, exactly as YARA's own build system makes them:

* `libyara/modules/module_list` is **empty**. No optional modules are compiled, so rules
  that use `pe`, `elf`, `hash`, `math`, `magic`, `cuckoo`, `dotnet`, `dex` or `macho`
  fail at compile time with "unknown module". This is a real limitation, reported to the
  user by YARA itself.
* `USE_NO_PROC` selects upstream's `proc/none.c`. Process-memory scanning is not
  available on this target, so no ptrace surface and no `/proc` dependency exists.

Supported and exercised in a guest: rule compilation from source files; text strings
(`ascii`, `nocase`), hexadecimal strings with wildcards and jumps, regular expressions;
conditions with string counts, offsets, `filesize`, `uint16` and boolean operators;
meta blocks; accurate per-rule match output and `-s` string offsets; compiler
diagnostics with file/line and failure exit status; repeated scans and clean teardown.
The engine runs unprivileged in Ring 3, requests no capabilities, and scans only files it
is given.

Not supported: the modules above, process scanning, multi-process shared scanning
options that depend on them, and the `yarac` compiler (the CLI compiles text rules
itself). No claim of YARA compatibility beyond what the tests show is made.

## 3. Tiger Security Tools

A native TigerGlass window (`kernel/src/apps/security_tools.rs`) that reads the actual
TigerPKG registry, lists only the collection tools this build knows (`ENT`, `YARA`) with
the version and publisher it found, shows usage and description, reports incomplete
installations, and starts an installed tool through the same fork+exec path as `launch`.
It never fabricates a row: an absent tool is shown as not installed.

The window is hosted by the kernel because reading the registry and starting a registered
executable are trusted desktop actions; it grants no privilege and the tools themselves
run unprivileged in Ring 3. It is not a Ring 3 process, which is a deviation from the
"userspace application" wording of the phase request and is reported as such.

The acceptance gate opens the window from the real launcher, checks that it reports the
two installed tools it found in the registry, then presses Enter and requires the spawn
log line `security-tools: launched org.tigeros.<tool> as PID <n>`; the launched executable
is the installed, signed one from `/home/tiger/Applications`.

## 4. Other tools

Only ENT and YARA are shipped as security packages. `hexdump`, `cat`, `grep`, `stat`,
`ls` and the rest of the Terminal are original TigerOS utilities, not upstream ports, and
are not listed as part of the security collection. Nmap, Wireshark, Ghidra and Metasploit
are **not** implemented and are not claimed.

## 5. Limits

* YARA has no modules and no process scanning (above).
* The edition is one OS and one kernel source; the Security install image enables one
  compile-time feature (provisioning + Security Tools window) that the Desktop product
  omits to protect its 128 MiB boot budget. There is no separate Security kernel tree.
* The validation build uses the test publisher; production signing is a build-time input.
* The Security Tools window is kernel-hosted (above).
* No raw sockets, packet capture, disk access or unrestricted SMP is exposed to any
  application; TIG-SEC-002 restrictions are unchanged.
