# Package trust: signed `.tapp` packages

**Purpose:** what a `.tapp` signature covers, where the trusted keys come from, and what the
model does *not* provide.
**Assumes:** [APPS.md](APPS.md) for the lifecycle and [ABI.md](ABI.md) for the program contract.

## Format 2

A package is still one file:

```text
"TIGERAPP" | u16 format=2 | u16 flags | u32 manifest length | u32 file count
manifest (UTF-8 key = value)
per file: u16 path length | path | u32 size | SHA-256(content)
file contents, in table order
u8 has_signature
64-byte ECDSA P-256 signature (r ‖ s), when has_signature = 1
SHA-256 of everything above (the trailing checksum)
```

Format 1 (Phase 34) still parses and can be inspected, but never installs: it has no
signature and there is nowhere to put one.

## What the signature covers

The signed message is a domain tag, `TIGEROS-TAPP-SIGNATURE-V2\0`, followed by the SHA-256
of the package body: header, manifest text, file table and every file's bytes. Because the
manifest is inside that body, a signature covers the package id, version, display name,
declared executable, declared permissions, dependency list, system-interface requirement and
every path and content hash. Changing any byte of any of those, then recomputing the
trailing checksum, still fails verification: the checksum is not a signature.

ECDSA P-256 with SHA-256 comes from the RustCrypto `p256` crate 0.14 (`ecdsa`,
`elliptic-curve`), a reviewed Rust implementation; signing is deterministic
(RFC 6979) and no cryptography is implemented here. The choice is deliberate: the
Ed25519 implementation available in this dependency tree crashed the host compiler
during freestanding code generation, so the verified alternative already present in
the tree was used instead.

## Where trusted keys come from

`/etc/trusted-publishers`, in the read-only initramfs:

```text
# comments are allowed
ecdsa-p256 <66 hex characters> <display name>
```

Ring 3 cannot write it; only the image builder installs it. Unless the builder supplies its own list (`build/trusted-publishers` from `app-trust`, or the validation harnesses' test publisher), an image gets `assets/trusted-publishers`, which holds the public key of the
`tiger-packages` repository ([PACKAGES.md](PACKAGES.md)). That key's private half is kept outside both repositories. An absent, unreadable or
malformed file trusts **nobody** and installation is disabled. The kernel logs
`trusted publishers: N` at install time, and a malformed file is reported as such.

To produce the file for a real deployment:

```text
cargo xtask app-package --path my-app --key publisher.key      # sign a package
cargo xtask app-trust --key publisher.key --name "My Publisher" # build/trusted-publishers
cargo xtask image                                              # installs it into the image
```

`publisher.key` holds a 32-byte P-256 private key as 64 hexadecimal characters on its
first non-comment line; the trust file records its 33-byte compressed public key. **The private key stays on the development host.** It is not in the guest,
not in an image and not in this repository. The validation harnesses use a published test
seed (`xtask/src/trust.rs`) and install only that seed's public key in their images.

The `.tapp` `publisher = ` field remains a claim: the name shown for a verified package is
the name in the trust file whose key matched, not the string the package carries.

## What is refused, and what it costs

Refused before anything is written:

* no signature (`Unsigned`);
* a signature no trusted key verifies, including a package altered after signing
  (`Untrusted`);
* missing dependency (`MissingDependency`), checked against the installed registry;
* every structural problem format 1 already refused: truncation, checksum damage, bad
  paths, duplicate entries, oversized entries, non-ELF executables, newer ABI, requested
  privileges, corrupt icons.

Uninstalling an application that another installed application depends on is refused
(`RequiredBy`) until the dependent is removed.

## The Security edition's first-boot provisioning

A TigerOS Security installation carries signed packages in `/usr/share/packages` and
installs them on its first boot through the same `tiger_pkg::install` path, with the same
trust file and the same refusals. `kernel/src/provision.rs` runs before the desktop,
requires `/etc/edition` to say `security`, and writes `/home/tiger/.security-provisioned`
on the data disk so a later boot never reinstalls a tool the user removed. It has no
network path and accepts nothing from the host. See
[SECURITY_PHASE36.md](SECURITY_PHASE36.md).

## Limits — do not overstate this

* **Not a verified boot chain.** The kernel and initramfs are trusted as delivered. A
  malicious kernel image bypasses all of this.
* **No revocation, expiry or rollback protection.** A trusted publisher's old, validly
  signed package installs if `--update` is passed; there is no version floor and no
  "this key was compromised" mechanism beyond editing the trust file and rebuilding.
* **No authenticated distribution.** The trust file decides *who*, not *how the bytes
  arrived*. Downloading over plain HTTP and installing a correctly signed package is safe
  against modification but leaks metadata and is not a private channel.
* **No transparency log, timestamp or counter-signature.** Signature time is not proven.
* **One publisher list per image.** Rotating a key means a new image; there is no
  on-device key management and no per-application publisher pinning.

These are the reasons package signing is described as *package authentication*, not as a
secure update system.
