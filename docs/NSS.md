# Mozilla NSS on TigerOS

Phase 32 links an authentic Mozilla NSS stack into TigerOS userspace and runs it
in Ring 3: freebl and NSS utility code, softoken/PKCS#11, the SQLite certificate
database, the classic X.509 chain verifier, and libssl. A native test client
performs a real TLS 1.2 handshake against a controlled host TLS server, verifies
the server certificate and hostname, and receives an HTTP/1.1 response over the
encrypted channel.

This is a **compatibility/research milestone**, not a production security
release. It does not make Gecko, Firefox, a general public-web trust store or a
production TLS deployment exist. The implementation and limits are stated below.

> **Related claims — keep these separate.** NSPR is [NSPR.md](NSPR.md); Mozilla
> implementation status is [FIREFOX_PORT.md](FIREFOX_PORT.md) and
> [FIREFOX_REQUIREMENTS.md](FIREFOX_REQUIREMENTS.md). Tiger Browser's own rustls
> stack is [BROWSER.md](BROWSER.md), not NSS TLS. The canonical claim index is
> [docs/README.md](README.md#browser-and-mozilla-which-document-answers-what).

## Source and version assessment

| Item | Value |
| --- | --- |
| Product | Mozilla NSS |
| Version | 3.28.6 (`NSS_VMAJOR 3`, `NSS_VMINOR 28`, `NSS_VPATCH 6`) |
| Source | `security/nss` in the Firefox 52.9.0esr release source |
| Archive | `build/ext/firefox-52.9.0esr.source.tar.xz` |
| SHA-256 | `c01d09658c53c1b3a496e353a24dad03b26b81d3b1d099abc26a06f81c199dd6` |
| NSPR | 4.35, the SHA-256-pinned TigerOS NSPR port |
| Toolchain | Clang/LLD from the TigerOS C build, static Ring 3 executable |
| Licence | Mozilla Public License 2.0 (`security/nss/COPYING`) |

The release tarball is the pinned source revision; no separate upstream Git
revision is embedded. `xtask/src/nssstack.rs` verifies the archive checksum
before using the tree. The NSS sources are compiled from the release tree; the
only TigerOS-specific sources are the platform RNG, the static-softoken glue,
the internal-module loader shim, and a declaration-only `syslog.h` for an
unused Unix include in `sslsnce.c`.

### Security assessment

NSS 3.28.6 is an old Firefox-ESR-era release (NSS 3.28 dates from 2017), not a
currently maintained security branch. This phase did not perform a CVE-by-CVE
audit and does not claim that its cipher policy, protocol implementation or
certificate parser is suitable for production use. It is kept as a controlled
compatibility target because the rest of the port and the test corpus already
depend on the pinned Firefox 52.9esr tree.

What did execute:

* TLS 1.2 with `TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256` (0xc02b), forward
  secret ECDHE key exchange and a P-256 server key.
* NSS's own certificate parser, trust database, chain builder, validity-period
  checks and hostname matcher.
* NSS's own DRBG, softoken, freebl algorithms and PKCS#11 dispatch.

What is **not** claimed:

* TLS 1.3, even though this source tree contains draft TLS 1.3 code. The
  fixture negotiated TLS 1.2 and no TLS 1.3 result is claimed.
* Modern cipher-policy parity, current CVE status, FIPS validation, client
  certificates, OCSP enforcement, certificate transparency, HTTP/2 or a
  production trust store.
* General public-web compatibility. The only server used in the verified test
  is a local fixture whose test CA is trusted solely by a disposable validation
  image.

## What is built

`cargo xtask nssinit`, `nssdb`, `certverify` and `nsstls` build a static
validation executable from Mozilla's sources:

| Layer | Mozilla modules used | Purpose |
| --- | --- | --- |
| freebl | The Phase 31 hash/HMAC/AES/RSA/DRBG set, expanded with EC, DSA, DH, chacha20/poly1305, TLS PRF, Camellia, SEED and MPI/ECL arithmetic | Cryptographic primitives used by softoken and libssl; no algorithm is reimplemented by TigerOS |
| nssutil | DER/ASN.1, OID, base64, PKCS#1 signature, error strings, locks and compatibility helpers | Mozilla utility layer |
| softoken | `lib/softoken/pkcs11.c`, mechanisms, object/session handling, SDB, key/PBE code and softoken version | Genuine software token and PKCS#11 |
| base/dev/pki | Arena, error, hash/list, device token and legacy PKI bridge | NSS initialization and token plumbing |
| pk11wrap | PKCS#11 wrappers, certificate/slot/session code (with `pk11load.c` replaced by the static loader shim) | NSS-to-softoken bridge |
| certdb/certhigh/cryptohi | Certificate database, trust, extensions, policy, CRL and signature verification | X.509 and trust decisions |
| nss | `nssinit.c`, options and version | `NSS_Init`, shutdown and version reporting |
| libssl | `lib/ssl` protocol sources from NSS 3.28.6 | TCP TLS client, record layer, handshake and certificate authentication |
| SQLite | SQLite amalgamation 3.46.1 | NSS's real `sql:` certificate/key database format |

The NSS certificate verifier is the classic verifier (`NSS_DISABLE_LIBPKIX`);
libpkix is not built. NSS is linked into each test executable rather than
loaded as `libsoftokn3.so`; the softoken entry points are still Mozilla's
`NSC_*` implementation.

## The SQLite inode prerequisite

NSS's SQLite SDB opens `cert9.db` and `key4.db`. SQLite keys its in-process
locking table by `(st_dev, st_ino)`. TigerOS's VFS has no native inode number,
so libc previously returned zero for both fields and SQLite treated unrelated
database files as the same file, serializing them and failing certificate-store
writes.

`userland/libc/src/sys.c` now gives a path a deterministic inode identity:

* `stat` derives `st_ino` from an FNV-1a 64-bit hash of the pathname and
  reports `st_dev = 1`.
* libc records the pathname used to open each descriptor (bounded by the ABI's
  128-descriptor limit). `fstat` uses that path, so it agrees with `stat`.
* `dup`, `dup2` through libc and `fcntl(F_DUPFD)` copy the pathname identity;
  `close` releases it.
* The kernel ABI is unchanged. This is metadata for POSIX clients, not a new
  persistent filesystem inode.

`certverify` checks the invariant directly: `fstat(cert9.db)` equals
`stat(cert9.db)`, a duplicated descriptor keeps the identity, and `cert9.db` and
`key4.db` have different inodes. The broader runtime suite also went from
137/144 to **144/144** after this fix.

## Guest-verified functionality

All results below are from Ring 3 guest executions under QEMU/OVMF TCG; a host
build does not count.

| Command | Checks | Result |
| --- | --- | --- |
| `cargo xtask pkcs11 --tcg --mem 512` | 24 PASS | softoken function list, C_Initialize, slots/tokens, 161 mechanisms, session, SHA-256, random, RSA public-key verification, tampered/altered rejection, invalid slot, close, finalize and reinitialize |
| `cargo xtask nssinit --tcg --mem 512` | 11 PASS | NSS 3.28.6, real softoken slot/token, SHA-256/SHA-1 through `PK11_HashBuf` with FIPS vectors, shutdown |
| `cargo xtask nssdb --tcg --mem 512` | 9 PASS | create/open SQLite `cert9.db` and `key4.db`, default cert DB, internal key slot, reopen and shutdown |
| `cargo xtask certverify --tcg --mem 1024` | 34 PASS | CA/intermediate/leaf import and trust, positive chain, SAN hostname, wrong hostname, expired, not-yet-valid, untrusted CA, tampered signature, missing intermediate, DB reopen and persisted trust flags |
| `TIGEROS_QEMU_CPU=max cargo xtask nsstls --tcg --mem 1024` | 34 PASS | strong entropy, verified TLS 1.2 handshake, HTTPS/1.1 request and response, repeated expired/wrong-name/untrusted/not-yet-valid/interrupted rejection, abrupt post-handshake truncation rejection, shutdown |

`certverify` uses an isolated test CA and fixtures generated by
`userland/ports/nss/generate_cert_fixtures.py`. The tampered certificate has a
distinct issuer/serial identity so NSS imports it and then rejects its invalid
signature; it is not a duplicate of the valid leaf. The test CA is never
installed in the product trust store.

## TLS and the native HTTPS client fixture

`nsstls` uses NSPR sockets and genuine NSS libssl:

1. `PR_Init`, `NSS_InitReadWrite`, softoken PIN/authentication.
2. Import the test CA into the SQLite trust DB with explicit
   `CERTDB_TRUSTED_CA | CERTDB_VALID_CA` flags.
3. `PR_NewTCPSocket`/`PR_Connect` to the controlled host at `10.0.2.2:8443`.
4. `SSL_ImportFD`, `SSL_ResetHandshake(..., PR_FALSE)`, `SSL_SetURL("tiger.test")`.
5. `SSL_ForceHandshake`; NSS verifies the server chain, validity and hostname.
6. `SSL_GetChannelInfo` reports TLS 1.2 and
   `TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256`, 256-bit server key.
7. Send a real `GET / HTTP/1.1` in a partial-write loop; read the response
   through a partial-read loop with `Content-Length` framing and truncation
   detection.
8. Close the TLS descriptor, clear the client session cache and `NSS_Shutdown`.

The controlled server is `scenario06::serve_tls`, a real host-side rustls TLS
server using the certificates in `tests/fixtures/tls`. Its valid certificate is
`tiger.test` and the guest reaches it through QEMU user networking
(`10.0.2.2`). Four deliberately wrong certificate fixtures are served on
adjacent ports: expired, wrong hostname, an untrusted issuer, and a
CA-signed not-yet-valid certificate. Their CAs are imported only into the
disposable validation image. Port 8447 accepts and immediately closes without
a ServerHello; port 8449 completes a verified handshake, reads the request, and
then closes without an HTTP response to test transport truncation.

Observed reasons for rejection:

| Fixture | NSS result |
| --- | --- |
| expired certificate | `-8181` (`SEC_ERROR_EXPIRED_CERTIFICATE`) |
| not-yet-valid certificate | `-8181` (`SEC_ERROR_EXPIRED_CERTIFICATE`; NSS's classic validity error) |
| wrong hostname | `-12276` (`SSL_ERROR_BAD_CERT_DOMAIN`) |
| untrusted issuer | `-8179` (`SEC_ERROR_UNKNOWN_ISSUER`) |
| interrupted handshake | `-5961` (`PR_CONNECT_RESET_ERROR`) |
| abrupt close after handshake | handshake succeeds; zero response bytes, reported as truncation, never HTTP success |
| valid chain | handshake succeeds; HTTP 200, 417 body bytes, 500 total bytes |

No application request is sent after a failed handshake. Each certificate
rejection is repeated twice, and the abrupt-close fixture uses a fresh
connection; all descriptors are closed and the final `NSS_Shutdown` is checked,
which catches leaked SSL/session references.

### Entropy gate

`nsstls` fails closed before NSS initialization when the kernel reports
`ready=0` or `strong=0`. On QEMU's default CPU the boot is
`ready=1 strong=0 quality_bits=256 rdrand_words=0`; the test stops with a
failure and never attempts a handshake. With `TIGEROS_QEMU_CPU=max` the kernel
reports `strong=1 quality_bits=4352 rdrand_words=64`, and the handshake is
allowed.

This is an explicit test policy, not a general hardware guarantee. Production
boots without a hardware entropy source must remain fail-closed until a
trusted entropy source is established. TigerOS's kernel CSPRNG is a ChaCha20
generator with key erasure; NSS's `RNG_SystemRNG` reads it through `getrandom`
and rejects short reads. No weak fallback seed is used.

## Explicit limits

* **No Gecko, Firefox, XPCOM or Necko.** NSS running is not browser
  compatibility. Gecko's platform adapters, widget/graphics integration,
  process model and trust-store policy are absent.
* **No public-web trust store.** The test CA exists only in the disposable
  validation image. A public HTTPS test was not attempted.
* **TLS 1.2 fixture only.** No TLS 1.3, HTTP/2, QUIC, client certificates,
  OCSP/CRL enforcement, certificate transparency, session resumption across
  reboot or proxy support is claimed.
* **Legacy NSS.** The source is not a maintained security release; see the
  assessment above. An eventual Firefox port should use a supported NSS
  release rather than promote this one to production.
* **Static validation images.** The NSS executables and SQLite are separate
  large-payload test images (initramfs about 3.4–3.7 MiB), not part of the
  128 MiB product initramfs. The product image is unchanged.
* **No shared NSS libraries or command-line tools.** There is no
  `libsoftokn3.so`, `libssl3.so`, `certutil` or `bltest` TigerOS package.
* **NSS API limits observed.** NSS 3.28.6's SHA-256 ending API ignores a short
  output capacity, and some softoken invalid-argument paths do not validate a
  null buffer; those are upstream behaviours and are not used as TigerOS
  success evidence.

## Commands and evidence

```text
cargo xtask pkcs11 --tcg --mem 512
cargo xtask nssinit --tcg --mem 512
cargo xtask nssdb --tcg --mem 512
cargo xtask certverify --tcg --mem 1024

# TLS requires the explicit hardware-seeded QEMU CPU:
TIGEROS_QEMU_CPU=max cargo xtask nsstls --tcg --mem 1024
```

Evidence is written under `build/nssstack/`:

* `pkcs11test-result.txt`, `nssinit-result.txt`, `nssdb-result.txt`,
  `certverify-result.txt`, `nsstls-result.txt`
* `*-serial.log` for each guest boot
* `data-*.img` disposable writable disks

`cargo xtask firefox-runtime --tcg --mem 1024` is the inode/path regression gate
and reports **144/144**. `cargo xtask ctest --tcg --mem 1024` reports
**67/67** across two boots.
