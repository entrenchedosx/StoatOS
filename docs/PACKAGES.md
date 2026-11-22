# Getting and installing packages

**Purpose:** how a person gets an app from the public package repository into TigerOS, and how the repository
is kept. **Assumes:** [APPS.md](APPS.md) for what a package is and [PACKAGE_TRUST.md](PACKAGE_TRUST.md) for the
signing model.

The repository is [github.com/entrenchedosx/tiger-packages](https://github.com/entrenchedosx/tiger-packages). It holds
the signed `.tapp` files (`packages/`), their checksums (`SHA256SUMS`, `packages.txt`), the public signing key
(`trusted-publishers`) and the source changes the LGPL requires for the bundled TinyCC (`source/tinycc/`). The same
files are attached to its releases.

## Install in four steps

```text
cargo xtask get --list                  # what is available
cargo xtask run --package yara          # download, verify, start TigerOS with it ready (repeat --package for more)
```

In TigerOS: open **Apps**, click **Install** under **Ready to install**, check the review, click **Install**.
Then run it (`yara RULES TARGET` in the Terminal; `Code` from the launcher). It stays installed across restarts.

`--package` also takes a path to a `.tapp` you downloaded by hand. TigerOS itself cannot download over HTTPS yet,
so the download happens on the host.

## What the commands do

| Command | Effect |
| --- | --- |
| `cargo xtask get` | Lists the repository's `packages.txt`. |
| `cargo xtask get <name>...` | Downloads into `build/tiger-packages/`, checks the SHA-256 against `packages.txt`, then checks the package the way the installer will (structure, ids, a signature from a key in `assets/trusted-publishers`). A package that fails is deleted. |
| `cargo xtask run --package <name or file>...` | Builds the normal image with the packages in `/usr/share/packages` (512 MiB machine; they are too large for the 128 MiB boot image) and starts QEMU. |
| `cargo xtask app-sign --path in.tapp --key publisher.key [--out out.tapp]` | Signs, or re-signs, a package. Used by the maintainer. |
| `cargo xtask pkgflow --tcg` | Acceptance test: fetches two packages exactly as `get` does and installs them through the Apps window with real keyboard and mouse input, on an image with no test publisher. |

`TIGER_PACKAGES_URL` replaces the repository address (a fork, a mirror, or `file:///...` for a local checkout).

## Who is trusted

The default image trusts one publisher, **TigerOS Packages**: the key in `assets/trusted-publishers`. Its private
half is held by the repository maintainer and is in neither repository. A signature shows that the maintainer
published the file and that it was not changed; it says nothing about whether the software is safe. A fork that wants
its own packages signs them with its own key and replaces that file. Nothing is revoked or expired automatically:
rotating the key means a new `assets/trusted-publishers` and new images ([PACKAGE_TRUST.md](PACKAGE_TRUST.md)).

## Limits

* No in-OS download. The package reaches the guest at start-up, not while it runs.
* Packages in `/usr/share/packages` live in the read-only boot image, so a package handed over with `--package` is
  offered again at every start until it is installed, and is listed only while it is not installed at that version.
* Maintainers add a package by signing it, adding its line to `packages.txt` and `SHA256SUMS`, and releasing it.
