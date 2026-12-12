# Getting and installing packages

**Purpose:** how a person gets an app from the public package repository into StoatOS, and how the repository
is kept. **Assumes:** [APPS.md](APPS.md) for what a package is and [PACKAGE_TRUST.md](PACKAGE_TRUST.md) for the
signing model.

The public repository is [StoatPackages](https://github.com/entrenchedosx/StoatPackages). Its network publication is
not needed for the local acceptance path: a writable StoatOS volume carries a signed repository at
`/home/.stoatos/repository`, with an `index` and real `.sapp` archives in `packages/`. A repository checkout also
carries a host `packages.txt` listing, public publisher keys, and the source changes the LGPL requires for the
bundled TinyCC.

## Install from inside StoatOS

The Terminal has a package catalogue built from three sources: the signed
repository index on the writable volume, the `.sapp` files staged in the boot
image (the `--package` flow and the Security edition's first-boot packages),
and archives already placed in the package cache. The product image itself
does not contain the optional Code executable. The data disk is seeded with the
repository, and Code installs from Apps or `install` through the same
transaction a user uses.

For a trusted publisher's direct HTTPS package link, open it in Browser and
press Ctrl+S to save it to Downloads. Open it in Files for review or pass its
path to `install` in the Terminal. StoatPKG verifies the publisher and the
package signature before changing the installed set.
`update` opens the official catalogue in Browser. Save it and run
`update ~/Downloads/stoatpackages.sidx` to apply a newer signed catalogue. Use
the path shown in Browser when saving a second copy.
`install <name>` opens a catalogue entry's package download when it needs the
archive. Save it and rerun the command. StoatPKG checks the complete archive
hash against the signed catalogue before installing. `upgrade` uses newer
versions already available locally.

```text
install help            # every package this system can install, with its state
install stoatdev        # by package name; dependencies are installed first
install stoatcode
install stoatcode --version 1.0.0
install /home/stoat/Downloads/app.sapp
search compiler
info stoatcode
list --installed        # what is installed
list --available        # the catalogue
list --updates          # installed packages a newer version is offered for
remove stoatcode        # same as uninstall; --purge also deletes its data
pkg verify              # re-check every installed and staged package
pkg history             # completed installs, upgrades and removals
pkg clean               # remove cached package archives
```

`install help` marks each row `ready` (the package file is on this system),
`installed`, or `download` (listed by the repository, not downloaded here).
Only real packages appear: a staged file is shown with the metadata in its own
signed manifest, and an index entry needs a file whose manifest matches it.
Installing by name uses the same transaction, signature check and dependency
check as installing a file path.

The security collection (ssdeep, foremost, pngcheck, argon2, XORSearch, xxhsum,
jhead, rhash, dump-pe, cstool, passwdqc, stoat-pcap, stoat-hash, stoat-fuzz and
brssl, plus the Security edition's ENT and YARA) has its own builder and guest
acceptance test:

```text
cargo xtask secsuite --tcg --mem 512
```

See [SECURITY_SUITE.md](SECURITY_SUITE.md) for what each tool answers, the pinned
upstream releases, the build-time adaptations and the limits.

Staging a package with the host toolchain:

```text
cargo xtask get                         # what the repository offers
cargo xtask run --package yara          # download, verify, start StoatOS with it ready (repeat --package for more)
```

In StoatOS, `install yara` installs it; or open **Apps** and click **Install**
under **Ready to install**. It stays installed across restarts. `--package`
also takes a path to a `.sapp` you downloaded by hand.

## What the commands do

| Command | Effect |
| --- | --- |
| `cargo xtask get` | Lists the repository's `packages.txt`. |
| `cargo xtask get <name>...` | Downloads into `build/stoat-packages/`, checks the SHA-256 against `packages.txt`, then checks the package the way the installer will (structure, ids, a signature from a key in `assets/trusted-publishers`). A package that fails is deleted. |
| `cargo xtask run --package <name or file>...` | Builds the normal image with the packages in `/usr/share/packages` (512 MiB machine; they are too large for the 128 MiB boot image) and starts QEMU. |
| `cargo xtask app-sign --path in.sapp --key publisher.key [--out out.sapp]` | Signs, or re-signs, a package. Used by the maintainer. |
| `cargo xtask pkg-index --path <dir> [--key publisher.key] [--out <file>]` | Builds and signs the repository index from the `.sapp` files in a directory. Files the installer would refuse are reported and left out. |
| `cargo xtask pkgflow --tcg` | Acceptance test: boots the product image twice on one persistent data volume, installs Code 1.0.0 from the signed on-disk repository, launches it from the launcher, checks Apps and its declared `.c` association, updates to 1.0.1 with settings kept, removes it, reinstalls it, refuses a truncated archive, and verifies the installed copy, integration and settings after reboot. Last recorded run: 84 checks, 0 failed; not re-run on this tree. |

`STOAT_PACKAGES_URL` replaces the repository address (a fork, a mirror, or `file:///...` for a local checkout).

## Who is trusted

The default image trusts one publisher, **StoatOS Packages**: the key in `assets/trusted-publishers`. Its private
half is held by the repository maintainer and is in neither repository. A signature shows that the maintainer
published the file and that it was not changed; it says nothing about whether the software is safe. A fork that wants
its own packages signs them with its own key and replaces that file. Nothing is revoked or expired automatically:
rotating the key means a new `assets/trusted-publishers` and new images ([PACKAGE_TRUST.md](PACKAGE_TRUST.md)).

## Repository index

The catalogue is `index` at the repository root, generated by
`cargo xtask pkg-index`. It is plain text and carries a publisher signature:

```text
stoatpkg-index = 1
generated = 1764547200

[package]
id = stoatdev
name = StoatDev
version = 1.0.0
description = C compiler, C library and SDK headers for StoatOS
category = Development
license = MIT + LGPL-2.1
abi = 1.4
arch = x86_64
download = 1252352
installed = 1222000
sha256 = ...
file = stoatdev-1.0.0.sapp
depends =

[signature]
algorithm = ecdsa-p256
value = ...
```

The signature covers every byte before `[signature]` with a domain tag, using
the same trusted-publisher keys that sign packages. Parsing is strict — an
unknown key, a duplicate field, a path in `file` or a missing section refuses
the whole index — and nothing in an unverified index is used, not even to list
what it claims. `generated` is the publisher's Unix time; a guest that already
has a newer index should refuse an older one.

## Limits

* **No network download yet.** The catalogue and installation work from the
  signed repository on the writable volume, packages staged in the image, or
  archives placed in `/home/stoat/.cache/stoatpkg/packages`. `pkg update`
  verifies the index the system has; it does not fetch a new one. Replacing
  the repository files on the volume is the supported local update path today.
* A package executable lives outside `/bin`: the launcher resolves it through
  the installed-application registry, and the package's `share/associations`
  file (covered by its signature) declares file types it can open. Removing
  the package removes those declarations with it.
* Packages in `/usr/share/packages` live in the read-only boot image, so a package handed over with `--package` is
  offered again at every start until it is installed, and is listed only while it is not installed at that version.
* Maintainers add a package by signing it, generating the index with
  `cargo xtask pkg-index`, and releasing the `.sapp`, `index`, `packages.txt`
  and `SHA256SUMS` together. `cargo xtask image` seeds the same signed layout
  into a fresh data volume, so the runtime gate and a normal product volume use
  one repository format.
