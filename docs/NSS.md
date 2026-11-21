# Mozilla NSS on TigerOS

Phase 31 ports authentic Mozilla Network Security Services cryptography into
TigerOS userspace. It does **not** port NSS's TLS stack, certificate database or
PKCS#11 module; this document states exactly what runs and what does not.

> **Related claims — keep these separate.** This page owns NSS. NSPR is
> [NSPR.md](NSPR.md); the Mozilla implementation record and requirement matrix
> are [FIREFOX_PORT.md](FIREFOX_PORT.md) and
> [FIREFOX_REQUIREMENTS.md](FIREFOX_REQUIREMENTS.md). HTTPS in the independent
> Tiger Browser is its own rustls stack, not NSS TLS; see [BROWSER.md](BROWSER.md).
> The canonical claim index is
> [docs/README.md](README.md#browser-and-mozilla-which-document-answers-what).

## Source and provenance

| Item | Value |
| --- | --- |
| Product | Mozilla NSS |
| Version | 3.28.6 (`NSS_VMAJOR 3`, `NSS_VMINOR 28`, `NSS_VPATCH 6`) |
| Source | `security/nss` in the Firefox 52.9.0esr release source |
| Archive | `build/ext/firefox-52.9.0esr.source.tar.xz` |
| SHA-256 | `c01d09658c53c1b3a496e353a24dad03b26b81d3b1d099abc26a06f81c199dd6` |
| Licence | Mozilla Public License 2.0 (`security/nss/COPYING`) |
| Prerequisite | TigerOS's NSPR 4.35 port (`docs/NSPR.md`), same archive and ABI |

The checksum is pinned in `xtask/src/nss.rs` and checked before the tree is
used. The extraction already in `build/ext/firefox-52.9.0esr` is the upstream
release tree; `lib/freebl` and `lib/util` are copied to
`build/ext/nss-3.28.6/tiger-src` and compiled there, so the verified source is
never edited in place. NSS 3.28.6 requires NSPR 4.13 or later and links the
existing NSPR 4.35 archive unchanged.

## What is built

`cargo xtask nss --build-only` compiles the subsets of NSS's own
`lib/freebl/manifest.mn` and `lib/util/manifest.mn` needed for the milestone:

| Library | Modules | Size |
| --- | --- | --- |
| `libfreebl.a` | 21 objects: `sha512.c` (SHA-256/384/512), `sha_fast.c`, `md5.c`, `md2.c`, `rawhash.c`, `alghmac.c`, `hmacct.c`, `rijndael.c`, `ctr.c`, `cts.c`, `gcm.c`, `rsa.c`, `rsapkcs.c`, `drbg.c`, `mpi/*`, and the TigerOS platform RNG | 380 KiB |
| `libnssutil.a` | 3 objects: `secitem.c`, `secport.c`, `secoid.c` | 127 KiB |
| `nsstest` | guest test program, static ELF | 159 KiB |

There is no `coreconf` TigerOS target. The module list is a deliberate subset
of Mozilla's manifest, compiled with the same freestanding Clang target as the
rest of the C runtime. The algorithm sources are unmodified. NSS's generated
`softkver.h`-dependent version module and its generated error-string table are
excluded because they are not part of the source tree and no ported module needs
them.

### The only platform source

NSS supplies one RNG backend per operating system (`unix_rand.c`, `win_rand.c`,
`os2_rand.c`). TigerOS's is `userland/ports/nss/tiger_rand.c`, a small platform
module that implements the same `RNG_SystemRNG` contract using the kernel CSPRNG
through ABI `GETRANDOM`. A short read sets `SEC_ERROR_NEED_RANDOM` and returns
zero bytes rather than seeding the DRBG with a partially filled buffer.
`RNG_SystemInfoForRNG` deliberately contributes nothing: TigerOS's DRBG already
mixes fresh kernel output on every seed and reseed, and adding pid/time values
would only add predictable material. NSS's DRBG (`lib/freebl/drbg.c`) is
unmodified.

## Guest-verified functionality

`cargo xtask nss --tcg --mem 512` boots TigerOS, runs `nsstest` in Ring 3 and
requires `nsstest: SUMMARY fail=0`. The 33 checks are authentic NSS calls with
published vectors:

* SHA-256: empty, `abc`, and the 448-bit multi-block FIPS 180-4 vector, split
  across two `SHA256_Update` calls; SHA-384 and SHA-512 empty and `abc`; a
  repeated hash to show contexts carry no shared state.
* HMAC-SHA-256 RFC 4231 cases 1, 2 and 3 through `HMAC_Create`/`HMAC_Update`.
* AES-128-CBC and AES-256-CBC NIST SP 800-38A F.2.1/F.2.2/F.2.5, encryption,
  multi-block chaining and decryption; an 8-byte key is refused.
* RSA PKCS#1 v1.5/SHA-256 verification through NSS's `RSA_CheckSign`: the valid
  signature is accepted and a tampered signature, a wrong digest and a
  truncated signature are all rejected. The key and signature are fixed test
  data generated once with OpenSSL 3.5.9 and embedded in `nsstest.c`.
* NSS DRBG output through `RNG_GenerateGlobalRandomBytes`: two consecutive
  requests differ and are not all zero.
* Platform primitives: `getrandom` directly, the kernel's `RANDOM_INFO` report,
  and a plausible RTC-derived UTC wall clock.

The guest also reports the entropy assessment instead of hiding it. On QEMU's
default CPU the kernel has no RDRAND and reports `strength=weak`,
`quality_bits=256` from timing jitter. With `TIGEROS_QEMU_CPU=max` the same test
reports `strength=strong`, `quality_bits=4352`, `rdrand_words=64`. NSS's DRBG is
a real CSPRNG in both cases, but a jitter-only seed is not claimed to be
strong. Certificate validation must not be enabled on a boot that reports
`strong=0` without an explicit policy decision.

## Explicit limits

* **No TLS, HTTPS or certificate validation.** NSS's TLS stack needs softoken
  (PKCS#11), a certificate database (DBM or SQLite), `pk11wrap`, `certdb`,
  `certhigh`, `cryptohi`, `pkix` and `ssl`. `cryptohi/secvfy.c` verifies through
  `PK11_Verify`, so freebl alone cannot validate a chain. None of those layers
  is ported or claimed. `pkcs11.c` does compile with the TigerOS toolchain,
  which makes the remaining work a porting task rather than a missing platform
  primitive, but it is not linked or executed.
* **No trust store.** `CERT_`/`PKIX_` APIs, hostname matching and validity-period
  checks have not run, so there are no positive or negative certificate results
  to report.
* **Upstream API behaviour, unchanged.** `SHA256_End` ignores `maxDigestLen` and
  callers must supply a 32-byte buffer; NSS accepts AES keys from 16 to 32 bytes
  in four-byte steps. Both were observed in the guest and are NSS's own
  contracts, not TigerOS changes.
* Static archives only; no shared `libfreebl3.so`, no `coreconf` target, no
  `bltest`/`certutil` command-line tools.
* Rust and C++ NSS components (`lib/ckfw`, PKCS#11 wrappers) are outside this
  milestone.

## Commands

```
cargo xtask nss --build-only                 # compile and link only
cargo xtask nss --tcg --mem 512              # guest known-answer tests
TIGEROS_QEMU_CPU=max cargo xtask nss --tcg   # same, with a hardware seed
```

Evidence: `build/nss/serial.log` and `build/nss/result.txt`.
