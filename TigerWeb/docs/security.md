# TigerWeb security architecture

## Executive summary

TigerWeb treats every HTML document, stylesheet, URL and network response as
untrusted. Rust eliminates memory-safety bugs in safe code, but it does **not**
make a browser secure. This milestone has bounded parsers, strict URL policy,
verified TLS and no code execution, but it has no renderer sandbox, no
cross-origin isolation, no CSP enforcement and no JavaScript engine.

Do not use TigerWeb 0.2 as a hardened browser for hostile public content. The
development desktop policy deliberately permits local files and loopback/private
network targets, which is appropriate only for development.

## Threat model

Assets and adversaries considered:

- A malicious web page trying to crash, exhaust memory/CPU, read local files,
  reach intranet services, spoof origins, or exploit parser/layout bugs.
- A malicious server returning oversized, malformed, chunked or redirecting
  responses.
- A network attacker tampering with plain HTTP or TLS.
- A compromised TLS certificate chain or wrong-hostname certificate.
- Future JavaScript content attempting to escape its origin or the renderer.
- Supply-chain compromise in crates used by the browser.

Out of scope for 0.2: local attackers with OS-level access, side channels,
hardware attacks, malicious browser extensions, and a full browser exploit
sandbox.

## Current controls

### Resource limits

Defaults from `tigerweb_core::ResourceLimits`:

| Resource | Default limit |
|----------|---------------|
| HTML document bytes | 4 MiB |
| HTTP response body | 8 MiB |
| DOM nodes | 100,000 |
| DOM depth | 256 |
| Attributes per element | 256 |
| CSS bytes (inline and external sheets) | 2 MiB |
| CSS rules | 10,000 |
| CSS declarations | 100,000 |
| Selectors per rule | 64 |
| Layout boxes | 200,000 |
| Text lines | 100,000 |
| URL length | 8 KiB |
| Redirects | 10 |
| Response header bytes | 64 KiB |
| Response header count | 100 |
| Subresources per document | 128 |
| Total subresource bytes | 32 MiB |
| Decoded image pixels per image | 4,194,304 |
| Total decoded image bytes | 64 MiB |
| Connect timeout | 10 s |
| Read/write timeout | 15 s |

`tiny_for_tests()` uses much smaller values to exercise every limit. Limits are
typed (`LimitKind`/`LimitExceeded`) and enforced at parse/network/layout
boundaries; exceeding one is a fatal, structured error, not a panic.

### URL and network policy

`Policy::strict()` (default) permits `http` and `https`, blocks `file:`,
loopback hosts (`localhost`, `127.0.0.0/8`, `::1`, `*.localhost`) and private,
link-local, broadcast or unspecified addresses (including `169.254.169.254`).
Plain HTTP is currently permitted by strict policy; a future production profile
should default to HTTPS-only. `Policy::host_development()` relaxes only file,
loopback and private-network access for local development; limits remain the
same.

`tigerweb-url` accepts only `http`, `https` and `file`; schemes such as
`javascript:`, `data:` and `blob:` are rejected before reaching the network
layer. URLs are length-checked, control-character checked, percent-encoded and
normalised. File URLs with a non-local host are rejected. Userinfo and
fragments are removed by `redact_url` before errors or logs display a URL.

Redirect targets are resolved and policy-checked again on every hop. Network
redirects cannot turn into local-file reads or arbitrary schemes: the client
only issues network requests for `http`/`https`, and unsupported targets fail
closed. There is no API to disable TLS verification, and no custom certificate
verifier that accepts all certificates exists.

### Transport and TLS

HTTP/1.1 responses are parsed strictly: valid status line, bounded headers,
rejection of obsolete folding and control characters, single consistent
`Content-Length`, chunked framing with bounded chunk lines and trailer
consumption, and bounded body reads. Requests use `Connection: close` and an
explicit user agent. Timeouts cover connect and reads/writes.

TLS uses `rustls` with the `ring` provider and `webpki-roots`. Certificate-chain
and hostname verification are performed by rustls defaults; ALPN is restricted
to `http/1.1`. A TLS failure is reported as a typed `NetError::Tls` error and
never silently downgraded to HTTP.

### Content handling

- No downloaded content is executed. There is no JavaScript engine.
- HTML/CSS parsers are total and bounded; malformed markup becomes diagnostics
  or replacement characters, never unchecked indexing.
- DOM mutation APIs validate node identity and tree relationships.
- Layout consumes only parsed, typed styles, bounded node counts and decoded
  images that passed the pixel/byte limits.
- Rendering writes only into a host-provided RGBA surface through a display
  list; page content cannot name arbitrary host paths.
- Text is decoded as UTF-8 lossily; invalid sequences become U+FFFD.
- External stylesheets and `<img src>` resources go through the same URL policy
  as documents. Each unique URL is policy-checked, count/byte-budgeted, fetched
  through a bounded four-worker pool, isolated from the rest of the page on
  failure, and never executed. CSS parsing is bounded; PNG decoding is bounded
  by response bytes, pixel count and a per-document decoded-image budget.
  Duplicate URLs share one body/decode within a document. There is no
  cross-page cache and no forced interruption of a blocking read already in
  progress, so a slow subresource can still delay that document's load.

### Memory safety and dependencies

Safe Rust is used throughout. Any `unsafe` must be documented and reviewed; the
milestone avoids it in engine code. Unsafe FFI exists indirectly in third-party
dependencies (for example TLS crypto and the host window library); those are
not browser engines.

Dependency audit: `cargo audit` was **not available** in the development
environment, so no automated advisory scan was run. This is a recorded gap, not
a clean bill of health. Add `cargo audit` (or an equivalent advisories check) to
CI before claiming supply-chain assurance. The dependency set is deliberately
small: `rustls`, `ring`, `webpki-roots`, `png`, `minifb` (desktop only) and
`criterion` (benchmarks only).

## What is not protected yet

- **No renderer sandbox or process isolation.** A parser/layout/paint bug runs
  in the browser process.
- **No origin isolation or site isolation.** The `Origin` type exists, but it is
  not yet used to partition storage, network or rendering.
- **No CSP.** CSP headers are parsed as ordinary headers and never enforced.
- **No cookie/storage controls.** Cookies are not implemented at all, so
  `Secure`, `HttpOnly`, `SameSite`, partitioning and clearing are future work.
- **No JavaScript sandbox.** Scripting is absent by design; adding it requires a
  separate security design.
- **No download or file-write path.**
- **No image sandbox or cross-page image cache quotas.** PNG decode is bounded
  per image and per document, and duplicate same-document images share one
  allocation, but there is no shared cross-page cache or global budget.
- **No permission prompts** because there are no powerful web APIs yet.
- **No certificate error UI**; failures abort the load.
- **No memory/idle-CPU quotas per page.**
- **No anti-fingerprinting or privacy features.**
- **No fuzzing or formal verification in this milestone.** Unit tests include
  hostile inputs, but they are not a substitute for continuous fuzzing.

## Roadmap to a hardened browser

1. **Process/domain isolation.** Renderer in a sandbox with a narrow IPC surface,
   seccomp-like syscall filtering on Linux hosts or TigerOS capability handles,
   and per-site resource budgets.
2. **Site isolation and origin enforcement.** Partition network cache, storage,
   cookies and renderer processes by origin; enforce same-origin policy on all
   future DOM APIs.
3. **CSP and security headers.** Parse and enforce `Content-Security-Policy`,
   `X-Content-Type-Options`, frame policies and HSTS; default to HTTPS-only.
4. **Cookies and storage.** A jar with `Secure`/`HttpOnly`/`SameSite`, origin
   scoping, expiry limits and a clear-data UI.
5. **JavaScript runtime.** A separate engine in an interruptible sandbox with
   explicit capability-based DOM bindings, no ambient filesystem/network access,
   watchdog termination and fuzzing.
6. **Continuous assurance.** Fuzz HTML/CSS/URL/HTTP parsers, run `cargo audit`
   and `cargo deny` in CI, pin and review dependencies, add ASan/UBSan builds
   for unsafe FFI, and commission external review before production use.
7. **TLS lifecycle.** A root-store update mechanism, certificate error UX,
   revocation strategy and tests against hostile certificates.

## Reporting

Security issues should be reported privately to the TigerOS project rather than
opened as public exploit reports. This document must be updated whenever a
security-relevant capability (scripting, storage, sandboxing, new network
protocols) is added.
