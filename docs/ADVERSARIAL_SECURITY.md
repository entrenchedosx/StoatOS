# TigerOS adversarial security and fault resilience

**Purpose:** the canonical record for hostile-input hardening: attack surfaces,
enforced privilege boundaries, confirmed findings, fuzzing coverage, stateful
adversarial tests and the gates that keep them from regressing. **Assumes:**
[STATUS.md](STATUS.md) for capability status and [ARCHITECTURE_HARDENING.md](ARCHITECTURE_HARDENING.md)
for the kernel panic/invariant ledger. This page owns the adversarial findings
and evidence; it does not claim a formally verified or fully sandboxed OS.

**Posture:** every website, executable, packet, file, IPC message, device
response and userspace request is treated as hostile. A parser returning an
error is acceptable; a panic, hang, unbounded allocation, ambient authority or
silent success is a defect. Findings are only marked fixed when a regression test
or gate exercises the real entry path.

## 1. Trust boundaries and assets

| Boundary | Untrusted input | Enforced boundary | Primary evidence |
| --- | --- | --- | --- |
| Web content → browser | HTML, CSS, SVG, PNG, HTTP/TLS bodies, scripts | `/bin/tiger-browser.elf` is Ring 3 with no launcher capabilities; page source never executes in the kernel | `cargo xtask browser`, `docs/BROWSER.md` |
| Page script → browser | SpiderMonkey stdout (DOM ops, fetch requests, storage) | One helper process per document, kernel `SANDBOX_SPAWN`, line protocol, bounded buffers, browser validates every operation | `cargo xtask browser`, this document |
| Content process → kernel | Every syscall | Restricted policy: path root, no spawn/exec, no raw network/DNS, no clipboard, no window, frame/thread/tree quotas | `cargo xtask firefox-foundation` (`ff-sandbox`) |
| Renderer → network | URLs, headers, cookies, responses | Browser owns the sockets; the content process has no ambient network; scheme allowlist (`http`/`https`), `file:` blocked from web origins; deny-by-default CORS with an origin model | `docs/BROWSER.md`, `ff-sandbox`, `cargo xtask browser` |
| Network → guest | IP/TCP/UDP/DNS/TLS bytes | Bounded parsers; DNS transaction/question validation; TLS certificate verification with no bypass | `cargo xtask dnstest`, `cargo xtask nsstls`, `ff-sandbox` |
| Userspace → kernel | Pointers, lengths, flags, descriptors, IPC records | Canonical-address, mapped/aliasing and length validation; descriptor ownership; capability checks | `cargo xtask ctest`, `cargo xtask security`, `syscall-test` |
| File/disk → VFS | Paths, tar, ELF, COWFS/snapshot metadata, `.tapp` | Bounded parsers, checksum validation, path policy, per-root confinement | `tools/hostfuzz`, `cargo xtask ctest` |
| Device → driver | MMIO capability fields, queue pointers, completion entries | Checked `drivers::bounds`, BAR validation, slot bounds; no MMIO outside a claimed BAR | `drivers::bounds::selftest`, `cargo xtask hardware` |
| Application crash → OS | Faulting Ring 3 threads | Per-process address spaces, NX/W^X, guard stacks, fault containment; kernel faults remain fatal | `cargo xtask gui-fault`, `cargo xtask ctest` |

### Assets

User files under `/home` and `/tmp`, browser profile/cookies/storage, TLS
session keys and certificate decisions, the clipboard, the kernel and device
state, other processes' memory, the package trust store and the integrity of the
running image. Web content must not reach any of them without an explicit,
kernel-enforced grant.

## 2. Browser containment

### Product browser runs in Ring 3

The product desktop launches the installed `/bin/tiger-browser.elf`; the desktop
does not launch the in-kernel compatibility browser. `kernel/src/apps/mod.rs`
returns an unreachable branch for the product `AppKind::Browser`, and the kernel
browser module is only compiled for the `legacy-desktop` feature. The browser is
a normal Ring 3 process with no capabilities (`for_app(BROWSER) == 0`), its own
address space, W^X/NX mappings, validated user pointers and a bounded window /
surface budget. The HTML/CSS/layout/PNG/SVG/JS bridge sources compile into the
Ring 3 executable from the same files used by host tests and fuzzers.

### Page JavaScript is a kernel-sandboxed content process

Before this pass, the browser started the pinned SpiderMonkey helper with the
ordinary unrestricted `SPAWNV` syscall. The helper was Ring 3, but it could read
the whole user tree, open raw IPv4 sockets, resolve names, use the clipboard and
create windows. Ring 3 alone is not a browser sandbox.

The helper now starts through `SANDBOX_SPAWN` (ABI 1.13) with these properties:

| Property | Value / effect |
| --- | --- |
| Root | `/home/tiger/.tiger-browser` — the helper may read/write only this tree, plus a read-only allowlist of five `/sys` information files and `/dev/urandom`/`/dev/random` (kernel CSPRNG; writes denied) |
| Driver | `/home/tiger/.tiger-browser/run.js`, rewritten per document; page source only |
| Spawn / exec | denied; the content process cannot create an unsandboxed child or replace its image |
| Raw network / DNS | denied; the browser owns sockets and returns fetched data over the validated protocol |
| Clipboard | denied |
| Window / surface | denied (`MAY_USE_WINDOW` clear; create syscall returns `EACCES`) |
| Frame quota | one eighth of usable frames, clamped to 4–64 MiB |
| Threads | 8, including the main thread |
| Process tree | 4 live processes; forking inherits the same policy and budget |
| Stdio | only the two mapped pipes; inherited file descriptors outside the root are replaced with a console |
| Integrity | the helper's SHA-256 is checked by the browser before launch; a mismatch refuses execution |

The kernel logs `sandbox: pid=<n> restricted root=/home/tiger/.tiger-browser`
and `/sys/sandbox` reports the same policy. `ff-sandbox` proves the kernel side
behaviorally (outside reads, `..`, `/sys/kmsg`, kill/exec/spawn, raw sockets,
DNS, clipboard, window, shared memory and AF_UNIX names, fork inheritance, tree
and thread limits). The browser gate additionally runs a page script that calls
the real SpiderMonkey `snarf()` primitive on `/bin/tiger-browser.elf`; the read
is refused, proving the helper is confined on its actual launch path.

### Message-boundary validation

The helper is untrusted code even though it is pinned: a memory-safety bug in
SpiderMonkey must not become browser authority.

* Startup needs no ambient data authority: the runtime's `/dev/urandom` read is allowlisted because it is kernel randomness, not a user-data stream. Denial of that device caused a startup retry loop during this pass, which is why the audit trail logs bounded path denials.
* Every protocol line is parsed by `js::parse`, which only recognizes the
  documented operations and treats malformed fields as absent/invalid.
* A single line is capped at 512 KiB and the unconsumed buffer at 2 MiB. A
  helper that floods without a newline is killed and reported, instead of growing
  browser memory without bound.
* Canvas command tails are capped at 16 arguments; fetch/header/body fields and
  DOM text are bounded by the line cap; the generated driver is capped at
  1.5 MiB and the page node snapshot at 4,000 nodes.
* Every DOM operation resolves ids through the browser-owned `js_nodes` map and
  bounds-checks the document; unknown/stale ids are ignored. There is no shared
  memory or pointer passed from the helper into the browser.
* Script-initiated `fetch`/XHR may only use `http`/`https`; web origins cannot
  navigate or fetch `file:`. Fetch redirects are re-checked against the same
  policy. `MAX_JS_FETCHES` bounds concurrent requests. A page-controlled method
  must be an RFC 9110 token, so a CR/LF in `init.method` cannot split the
  browser's request line; `Host`, `Cookie`, `Origin`, `Content-Length`,
  `Connection`, `Access-Control-*` and `Sec-*` headers supplied by a script are
  discarded; header count/name/value are bounded.
* Query replies and fetch events share the helper's stdin. The reply reader is
  kind-aware: a `C|<value>` canvas reply is accepted only for a canvas query,
  while a `C|<request id>|<hex>` fetch chunk is queued for the main loop. This
  prevents an in-flight body chunk from being mistaken for a resolve result.
* A helper crash, timeout or protocol flood ends only that document's content
  process; the browser frame loop continues.

### Origin model and cross-origin policy (TIG-ADV-005)

The browser has an explicit origin type (`origin::Origin`), and every
script-visible network decision consults it:

* A tuple origin is `(scheme, host, port)`, with the scheme and host lowercased
  and the scheme's default port normalized away. `HTTP://Example.com:80` and
  `http://example.com` are the same origin; a different scheme, host or port is
  not.
* `file:` and `about:` documents get an opaque origin. It never compares
  same-origin, even with itself, serializes as `null`, and can only be granted
  cross-origin access by a wildcard (never by an echoed `null`). Web content
  cannot read a local page, and two local documents do not share storage.
* The document origin is installed by the browser when the document is parsed
  (`show_html`), not reported by the content process. A live fetch captures its
  document origin at request time, so a navigation cannot retarget it.

The policy (`cors.rs`) runs in the browser process on the parsed response head,
before the status, any header or any body chunk is written to the helper:

| Request | Enforced behaviour |
| --- | --- |
| Same-origin | No grant needed. Cookies follow `RequestCredentials` (`same-origin` by default). |
| Cross-origin, simple | Carries the browser-computed `Origin`; the response must name that origin exactly in `Access-Control-Allow-Origin`, or use `*` when credentials are not included. Otherwise the fetch fails with a `TypeError` and nothing reaches the page. |
| Cross-origin, non-simple | A real `OPTIONS` preflight is sent first (no cookies, no body). The real request is written only when the preflight allows the method and every non-safelisted header; a refused preflight never becomes a request. |
| Cross-origin, `credentials: "include"` | Cookies may be sent and `Set-Cookie` honoured only when the response echoes the exact origin **and** sets `Access-Control-Allow-Credentials: true`; `*` is refused. A response without a grant discards its `Set-Cookie`. |
| Response headers | A cross-origin page sees only the CORS-safelisted response headers plus names in `Access-Control-Expose-Headers`. `Set-Cookie` is never exposed. |

Web Storage is keyed by the browser's origin, never a page-supplied string.
`sessionStorage` is partitioned by origin inside the tab, so a cross-origin
navigation cannot read the previous document's session values, while a
same-origin reload or navigation still sees them. One content process already
exists per document, and a navigation kills it and all of its fetches before the
next document is installed, so a compromised document cannot keep a handle
across an origin change.

**Gate evidence.** `cargo xtask browser --tcg --mem 1024` serves origin A
(`http://10.0.2.2:8081`) and origin B (`http://10.0.2.2:8083`) in one session and
asserts: the unpermitted read of B's `/cors-denied.txt` is rejected with a
`TypeError` and its body (`origin-b-secret-body`) never appears in the guest log;
the granted read of `/cors-allowed.txt` succeeds; an A same-origin read is
unaffected; B's `Origin` echo is `http://10.0.2.2:8081` even though the page tried
to set `Origin: http://evil.example`; `Access-Control-Expose-Headers` exposes the
named header and hides the other; a credentialed request round-trips its cookie
while a denied response's `Set-Cookie` never reaches the jar; the granted
preflight reaches B as `OPTIONS … acrm=POST acrh=x-tiger` and is followed by the
real POST, while a denied preflight never sends its POST. Navigating to B shows
A's local and session storage as `null`; navigating back shows A's values intact
and B's storage absent. The unchanged bad-certificate check still reports
`badcert-rejected=TypeError` with a certificate message.

### Canvas origin-cleanliness (TIG-ADV-014)

Images are fetched by the same browser HTTP path as pages and stylesheets, so
the origin model and the CORS response policy above are the single source of
truth for the taint decision. Provenance is recorded where the response is still
in hand, and the decision is made in the browser process that owns the pixels:

* A decoded bitmap carries an `ImageOrigin` (the response's origin plus whether
the response's `Access-Control-Allow-Origin` explicitly granted the *drawing*
  document's origin). It defaults to opaque, so a path that forgets to record
  provenance taints instead of leaking.
* A plain cross-origin `<img>` loads without CORS (no `Origin`, no grant) and its
  bitmap is marked unreadable. Drawing it paints the pixels and permanently
  taints the destination `CanvasState`.
* An `<img crossorigin>` load sends the browser-computed `Origin` and is checked
  with the same `cors::allow_response_headers` policy as fetch/XHR. A response
  that names the document origin produces an origin-clean bitmap; a response
  that names another origin (or no origin) fails the load and installs no
  bitmap at all.
* Same-origin images are clean without any grant. `file:` reads and images with
  unknown provenance are opaque and always taint; an opaque (`file:`, `about:`)
  document never reads anything by provenance alone. `data:`/`blob:` URLs are
  not accepted image sources by this browser, so there is no such bitmap to
  taint; content the document generates itself (fills, paths, gradients, text,
  `putImageData`) never taints.
* Cached image bodies are only reused for a same-origin image request of the
  same document, because a cache entry cannot carry the CORS grant of the
  response that filled it.
* Taint is sticky for a live backing store and propagates: `drawImage` accepts
  an `<img>` or another `<canvas>`, and a tainted canvas source taints the
destination even when the draw paints nothing. Resizing the canvas replaces the
backing store with a fresh clean one, as the specification defines.

Every pixel-read command (`row`/`getImageData`, `pngsize`+`pngchunk`/
`toDataURL`) is answered by the browser process with a `C|!<hex message>`
refusal when the canvas is tainted. The content process turns that into a
`SecurityError` and throws before any pixel byte is filled in or any base64
string is built, so there is no script-visible check to skip and no branch that
returns tainted bytes. TigerBrowser exposes no `toBlob`; both implemented read paths are
gated. The existing fetch response policy, content-root confinement,
`/dev/urandom` allowlist, sandbox markers, TLS verification and origin-keyed
storage are unchanged.

**Gate evidence.** The same two-origin browser session loads
`http://10.0.2.2:8081/taint.html`. Origin B serves `/img/secret.png` with no
`Access-Control-Allow-Origin` and `/img/granted.png` echoing the request
`Origin`. The gate asserts: drawing B's ungranted image and calling
`getImageData` throws `SecurityError`; `toDataURL` on that canvas also throws;
drawing the tainted canvas onward makes the second canvas's read throw;
B's CORS-granted image reads back its exact pixels (`taint-granted=ok`);
A's same-origin `/quadrants.png` still reads back (`taint-same-origin=ok`);
a CORS image whose response names `http://evil.example` never installs a bitmap
(`taint-cors-denied=clean`) and the browser logs the denial. The secret pixel
`94,1,190` never appears anywhere in the guest log, and neither does a leak
marker or a `data:image/png;base64` payload. Host-side logs prove the plain
image request carried no `Origin` while the CORS request carried
`http://10.0.2.2:8081`.

### What is still not enforced

* **No filesystem quota inside the content root.** The frame quota bounds memory,
  not disk writes; a compromised helper can fill its own directory. The root is
  dedicated and the helper binary is integrity-checked on every launch, so this
  is availability, not code-integrity, authority.
* **No seccomp-style syscall filter beyond the policy.** The kernel checks each
  restricted entry point; a new syscall added without a policy check would be a
  regression. `ff-sandbox` is the guard against that.

## 3. Confirmed findings

| ID | Severity | Component | Status | Evidence |
| --- | --- | --- | --- | --- |
| TIG-ADV-001 | HIGH | Page JS helper launched with unrestricted `SPAWNV` | **FIXED** | Content process now uses `SANDBOX_SPAWN`; browser gate asserts the kernel log, sandbox root and a denied `snarf()` of `/bin/tiger-browser.elf`; `ff-sandbox` covers the policy |
| TIG-ADV-002 | MEDIUM | `MAY_USE_WINDOW` reported but never checked | **FIXED** | `Policy::restricted` clear by default; syscall 16 returns `EACCES`; `ff-sandbox` checks both the flag and the real create call |
| TIG-ADV-003 | HIGH | SVG `parse_path` infinite loop on `Z` followed by a non-command byte | **FIXED** | A single attribute (`M0 0 Z.`) hung the browser UI thread; progress guard + 256 KiB data/100k point caps; unit test `close_path_followed_by_non_command_terminates`; corpus `tools/hostfuzz/corpus/svg-close-hang.html` |
| TIG-ADV-004 | MEDIUM | Unbounded JS protocol line/buffer accumulation | **FIXED** | 512 KiB line / 2 MiB buffer caps kill the content process; 20,000-line hostile parser test; `MAX_DRIVER_BYTES`, node and fetch caps |
| TIG-ADV-005 | HIGH | No CORS / origin isolation for scripted fetch/XHR | **FIXED** | `origin::Origin` (scheme/host/port, default-port and case normalization, opaque local origins) is installed per document; `cors::allow_response`/`preflight_allows` deny by default and grant only an exact `Access-Control-Allow-Origin` (or `*` without credentials); credentials, `Set-Cookie` and exposed headers are gated; method/header protocol validation added; storage and `sessionStorage` keyed by origin. Unit tests: `origin::tests`, `cors::tests`, `a_script_cannot_forge_framing_or_origin_headers`. Browser gate: two-origin suite (denied body absent, granted read, same-origin read, preflight, storage isolation, bad cert) |
| TIG-ADV-006 | MEDIUM (open) | Content root has no disk quota; helper binary is inside the writable root | **OPEN** | Frame/thread quotas are enforced; disk quota is not implemented. Integrity check prevents executing a modified helper |
| TIG-ADV-007 | LOW | Legacy in-kernel browser still contains the parser code | **CONTAINED** | Compiled only with `legacy-desktop`; product images launch `/bin/tiger-browser.elf`. Any future product use must revisit this |
| TIG-ADV-008 | HIGH (fixed) | No ASLR/KASLR, stack canaries or RELRO | **FIXED** | The kernel is an ET_DYN with only `R_X86_64_RELATIVE` relocations and boots under Limine KASLR; every process randomizes stack, mmap, TLS and thread-stack windows independently; static C/C++/SDK builds use strong canaries plus full RELRO, and Rust images carry full RELRO, enforced by the kernel after relocations and observed by `ff-mitigations`. Evidence: foundation 30/30 with `mitigation-kaslr/aslr/canary/relro`; browser and adversarial gates green (see §11) |
| TIG-ADV-009 | MEDIUM (open) | Kernel allocation exhaustion remains fatal | **OPEN** | The sandbox frame quota protects against a content-process OOM; a global kernel-heap exhaustion still reaches the fatal handler |
| TIG-ADV-010 | INFO | Panic-site inventory was previously over-broad | **FIXED IN PRIOR PASS** | 331 sites: 0 reachable panic macros, 208 justified invariants, 116 self-test-only, 7 legacy exclusions; see `ARCHITECTURE_HARDENING.md` |
| TIG-ADV-011 | MEDIUM | The first content-root policy denied `/dev/urandom`; SpiderMonkey retried the open and never reached its JS threads | **FIXED** | Random devices are now in the read-only allowlist; `ff-sandbox` checks `random-device-readable` and `random-write` (denied); the browser gate reached the script and passed all sandbox-file checks |
| TIG-ADV-012 | MEDIUM | ES-module resolves could consume a fetch chunk as their reply, failing a healthy dependency graph with 20 s timeouts | **FIXED** | `__ask` now accepts `C|<value>` only for canvas queries and queues `C|<request id>|<hex>` fetch chunks; unit regression `driver_does_not_consume_fetch_chunks_as_query_replies`; full browser gate passes every module assertion |
| TIG-ADV-013 | MEDIUM | A block-level `<canvas>` was omitted from the replaced-atom layout path, so the element and its paint item disappeared and no geometry probe was emitted | **FIXED** | `layout::collect` treats `canvas` as a replaced atom and block-replaced margins are applied; unit regression `block_canvas_is_a_replaced_atom_with_its_css_size`; canvas probes and pixel checks pass in the browser gate |
| TIG-ADV-014 | HIGH | `drawImage` of a cross-origin image did not taint the canvas, so `getImageData`/`toDataURL` could read another origin's pixels | **FIXED** | Image loads record `ImageOrigin` (response origin + explicit CORS grant for the drawing document) at completion; `<img crossorigin>` sends `Origin` and is checked by `cors::allow_response_headers`; unreadable sources taint `CanvasState` permanently and taint propagates through canvas sources; `row`/`pngsize`/`pngchunk` return `C|!…` and the driver throws `SecurityError` before any pixels exist. Unit tests cover same-origin, cross-origin with/without grant, wildcard, opaque sources and propagation; browser gate asserts refusal, no secret pixels in the log, granted/same-origin reads and onward taint |

The prior panic/QoS ledger is not repeated here. It contains the syscall,
COW/shared/file-backed memory, net/IPC, block-driver and parser fixes; this
document adds the browser sandbox and hostile-input fuzzing layer.

## 4. Fuzzing coverage

The stable gate is `tools/hostfuzz`: deterministic, dependency-light, no
coverage instrumentation required, and it compiles the production parser source.
The libFuzzer targets in `fuzz/` cover the same entry points for longer
coverage-guided campaigns; this host has stable Rust only and no `cargo-fuzz`
installed. The targets typecheck (`cargo check --manifest-path fuzz/Cargo.toml`
passes), but a plain `cargo run` cannot link libFuzzer's entry point on MSVC
(`LNK1561`); no coverage-guided campaign has run here.

| Surface | Target | Bounds exercised | Current evidence |
| --- | --- | --- | --- |
| HTML / CSS / cascade / layout / inline SVG | `hostfuzz` + `fuzz/browser_html` | malformed nesting, huge/absent attributes, selectors, `calc()`, transforms, path commands, hostile documents | 20,000 rounds, 99,969 cases, no panic (28 Nov 2026) |
| PNG decoding | `hostfuzz` + `fuzz/png` | chunk order/CRC, IHDR dimensions, filters, palette/`tRNS`, zlib output, checksum-valid mutations | same run; generated 1–24 px images across all five color types |
| JS bridge protocol | `hostfuzz` + `fuzz/js_protocol` | arbitrary bytes, unknown ops, over-long fields, malformed hex, oversized fetch/canvas tails | 20,000 hostile lines in `js::tests`; host fuzz target |
| URL / HTTP | `hostfuzz` | control characters, authority/port edges, chunked/`Content-Length` contradictions, overlong values | same run |
| DNS | `hostfuzz` | truncated names, compression loops, wrong question/id, malformed records | same run; production codec |
| ELF / tar / `.tapp` / icon | `hostfuzz` + `fuzz/binary` | truncated headers, overflowed offsets, duplicate paths, decompression bounds | same run |
| COWFS / snapshot | `hostfuzz` | checksum-valid random metadata, corrupted blocks, traversal paths | same run |
| Devices (NVMe/xHCI) | `drivers::bounds` host tests + boot selftest | hostile doorbell stride, capability windows, slot bounds | host tests 3/3; every hardware variant asserts `driver MMIO bounds: PASS` |

A **hang is a failure too**. `HOSTFUZZ_TRACE=1` records the current input per
phase; the SVG loop was found this way after a 60-second timeout at round 412.
The minimised input is now a permanent corpus file and a unit test. The gate
should be run under an external timeout; `cargo xtask adversarial` does that.

### Not covered

* No Miri run: the kernel/guest targets are freestanding and the host toolchain
  is stable; Miri would not model the `int 0x80` ABI or device MMIO.
* No ASan/UBSan guest run: the C toolchain builds freestanding images and does
  not ship a sanitizer runtime.
* No malicious-device QEMU fixture or IOMMU; hostile `DSTRD`/xHCI capability
  values are covered by host and boot checks, not a hostile emulated device.
* No libFuzzer corpus or coverage report from this machine (tooling absent).
* Fuzzing is not a proof: it raises the cost of an unknown parser bug, it does
  not establish absence.

## 5. Stateful adversarial testing

| Test | What it randomises / violates | Evidence |
| --- | --- | --- |
| `ff-sandbox` | outside/traversal paths, kernel logs, kill/exec/spawn, raw sockets, DNS, clipboard, window, AF_UNIX, shared memory, broker descriptors, fork inheritance, tree/thread quotas, process-info isolation | `cargo xtask firefox-foundation` |
| `ff-stress` | repeated process/thread waves, IPC and allocation pressure | same suite |
| `syscall-test` | malformed mmap/mremap/mprotect/munmap/madvise/sigaltstack/shm/socket/GUI/ABI arguments through `int 0x80` | `cargo xtask security` |
| `smp-mem-test` | cross-CPU COW, allocate/write/verify/release rounds, TLB shootdown | `cargo xtask smp` / `security` |
| `gui-probe` / `gui-flood` / `surface-probe` | stale/foreign handles, malformed and overflowing requests, wrong-buffer presents, quota, use-after-destroy, crash/exit while mapped | `cargo xtask smoke02` |
| `lowmem` / `exhaust-test` / `many-processes` | allocation failure, process-slot exhaustion, frame return | `cargo xtask ctest` / `smoke02` |
| `malformed-executables` | 117 damaged copies of a real ELF | `cargo xtask ctest` |
| `gui-fault` | supervisor/null/text/NX/SYSCALL/CLI faults, crash with an open window, desktop survival | `cargo xtask gui-fault` |
| Disk fault | install on a nearly full disposable disk, refused upgrade, intact old version, reboot | `cargo xtask disk-fault` |

## 6. Exploit mitigations: runtime truth

| Control | State | Evidence / limit |
| --- | --- | --- |
| NX / W^X kernel and user mappings | ENFORCED | Boot section-permission self-test; `vmtest`/crash probes |
| SMEP / SMAP | ENFORCED (CPUID-gated) | Boot assertion, `TIGEROS_QEMU_CPU=max` guest runs; no deliberate #PF negative control |
| Guard pages / stack overflow containment | ENFORCED | Guard-page self-test and fault run; kernel worker stack lacks a guard (documented) |
| User pointer / descriptor validation | ENFORCED | `syscall-test`, `badptr`, `fdtest`, host tests |
| Secure randomness | PARTIAL | Kernel CSPRNG; TCG default has no RDRAND, so boot entropy is timing-derived; TLS refuses weak policy |
| TLS certificate validation | ENFORCED (no bypass) | Valid chain, expired/wrong-name/untrusted/truncated rejection; no OCSP/CRL/HSTS |
| ASLR / KASLR | ENFORCED | Kernel ET_DYN + Limine slide (nonzero boot check); per-process stack/mmap/TLS/thread-stack slides are independent, nonzero and window-bounded; fork preserves the layout, exec replaces it |
| Stack canaries / RELRO | ENFORCED (static C/C++, SDK, Rust RELRO) | Static C/C++/SDK builds use `-fstack-protector-strong -mstack-protector-guard=global`; the guard is CSPRNG-seeded before constructors. Static/C and Rust images carry `PT_GNU_RELRO`, parsed with bounds checks and protected by `AddressSpace::protect_static` after relocations. Rust userland has RELRO but no compiler-emitted canary; PIE/dynamic C images remain loader-owned and are recorded below |
| Control-flow integrity | MISSING | No CET/CFI; Rust memory safety is the main mitigation |
| Per-process memory quota | PARTIAL | Restricted content processes have a frame quota; ordinary processes have no aggregate byte quota |
| Watchdogs / bounded execution | PARTIAL | Browser JS startup timeout and helper kill; no general desktop watchdog |

## 7. Fault injection

Existing evidence, not re-run in this pass unless stated:

* `cargo xtask gui-fault`: 47/47, supervisor/null/text/NX/SYSCALL/CLI faults and
  a crash with an open window; the desktop survives.
* `cargo xtask disk-fault`: install on an almost-full disposable disk, refused
  upgrade, previous version intact, reboot verified.
* `cargo xtask lowmem` / `ctest`: allocation failure returns `ENOMEM`, kernel
  services continue, frames return.
* `cargo xtask bootstress`: repeated cold boots classified by self-test result.
* The sandbox's own quota exhaustion is exercised by `ff-stress`; a content
  process that exceeds its budget dies instead of taking the machine down.

## 8. Validation record (29 November 2026)

* `cargo check -p tiger-rt -p tiger-client-apps` and `cargo check -p tiger-kernel --features nvme-test,usb-input-test`: pass.
* `cargo xtask build`: pass; `cargo xtask users`: pass.
* `hostfuzz --rounds 20000`: 99,969 cases in 13.7 s, no panic; the SVG close-path hang was found before the fix and no longer reproduces.
* `cargo check --manifest-path fuzz/Cargo.toml`: pass. A libFuzzer run is blocked because this host has no `cargo-fuzz`/nightly and the MSVC link has no entry point; the targets are not claimed as executed.
* `cargo xtask firefox-foundation --tcg --mem 1024`: **PASS**, 25 supervisor checks, 0 failures; the guest's hostile probe reports 48 checks and `denials=all`, including the new random-device read/write checks.
* `cargo xtask browser --tcg --mem 1024`: **PASS**, `278 checks, 0 failed` (`build/browser-gate-final.log`, run91). The content-process checks pass (helper started, SHA-256 verified, browser sandbox marker, kernel restricted root, `sandbox-file-api=function`, `sandbox-file-denied`, no `sandbox-file-escape`), every ES-module assertion passes, and the canvas geometry/probe checks pass. The module timeout was a protocol-namespace collision, not a sandbox or `/dev/urandom` failure: `__ask` treated every `C` line as a query reply, so a fetch body chunk (`C|<id>|<hex>`) arriving during a `resolve` query was returned instead of the `U|1|...` answer. The failed resolve marked `reexport.js` (and then `main.js`) as dependency failures. The reader now distinguishes `C|<value>` canvas replies from `C|<request id>|<hex>` chunks and queues the latter; `driver_does_not_consume_fetch_chunks_as_query_replies` guards the generated driver. The same run exposed and fixed a separate canvas layout defect: `layout::collect` omitted `canvas` from the replaced-atom path, so a block canvas disappeared; `block_canvas_is_a_replaced_atom_with_its_css_size` now covers its geometry and paint item.
* `cargo xtask browser --tcg --mem 1024` on the canvas-taint pass: **PASS**,
  `316 checks, 0 failed`, `STATUS=0` (`build/browser-gate-taint3.log`,
  `build/validation/debug-tcg-1024m-browser-disk128m-run96`). The two-origin
  canvas block asserts: B's ungranted `/img/secret.png` drawn into an A canvas
  makes `getImageData` throw `SecurityError` and `toDataURL` throw as well;
  drawing that tainted canvas onward makes the second canvas throw; B's
  CORS-granted `/img/granted.png` reads back exactly `18,142,74,255`; A's
  same-origin `/quadrants.png` still reads; a CORS image whose response grants
  `http://evil.example` never installs a bitmap (`taint-cors-denied=clean`) and
  the browser logs the denial. The guest log contains neither the secret pixel
  `94,1,190`, a `LEAK` marker, nor any `data:image/png;base64` payload. Host
  logs show the plain image was requested without `Origin` and the CORS image
  with `Origin: http://10.0.2.2:8081`. All prior origin-isolation, module,
  canvas, sandbox and TLS checks still pass in the same run.
* `cargo xtask browser --tcg --mem 1024` on the earlier origin-isolation pass: **PASS**,
  `304 checks, 0 failed` (`build/browser-gate-cors4.log`). The two-origin suite
  (A `http://10.0.2.2:8081`, B `http://10.0.2.2:8083`) passes every new check:
  the denied cross-origin read is refused with a `TypeError` and its body is
  absent from the guest log, the granted read succeeds, a same-origin read is
  unaffected, exposed/hidden headers behave, `Origin` cannot be spoofed by the
  page, a credentialed cookie round-trips while a denied `Set-Cookie` is
  discarded, a granted preflight is followed by its POST, a refused preflight
  never sends its POST, A's storage is invisible at B and intact on return, B's
  storage is invisible at A, and bad-certificate rejection is unchanged.
* `cargo xtask adversarial --tcg --mem 1024` on the same sources: **PASS**,
  `STATUS=0` (`build/adversarial-gate-cors.log`): host tests, 20,000-round
  deterministic fuzzing, and the guest sandbox/IPC/stress suite.
* `cargo xtask adversarial --tcg --mem 1024` on the canvas-taint pass: **PASS**,
  `STATUS=0` (`build/adversarial-gate-taint.log`): the adversarial host unit and
  property tests, 20,000 rounds of deterministic host fuzzing, and the guest
  sandbox/IPC/stress suite all completed with no new failure. The browser
  sandbox, restricted filesystem and OOM/quota behaviour were not changed by
  this fix.
* `cargo test -p tiger-client-apps --lib apps::browser`: 123 passed, 0 failed
  (`build/test-taint-final2.log`). The new regressions are
  `image::tests::a_bitmap_is_only_readable_when_its_response_allows_the_document`
  (same-origin, cross-origin without a grant, cross-origin with a grant,
  wildcard/credentialed and opaque sources),
  `canvas::tests::a_tainted_source_taints_its_destination_and_propagates`
  (taint, onward propagation through a canvas source, empty-rectangle draw and
  a clean source leaving the destination clean), and
  `cors::tests::the_raw_header_policy_used_by_cors_images_matches_the_parsed_head_policy`
  (wildcard without credentials, wildcard with credentials refused, exact
  origin, wrong origin, missing grant and a list-valued grant refused).
* `rustfmt --edition 2024 --check` passes on every touched Rust file and
  `git diff --check` is clean.
* `cargo xtask adversarial --tcg --mem 1024`: **PASS** on the final sources — workspace host tests, `hostfuzz` 99,969 cases, and the guest sandbox/stress suite (25/25 supervisor checks, 48 hostile probes, `denials=all`) all completed in one gate (`build/adversarial-gate-final3.log`).
* `cargo xtask lint` is **not green** for the whole tree: it still reports pre-existing unformatted regions in other browser/xtask files. The two files changed for this fix, `kernel/src/apps/browser/js.rs` and `kernel/src/apps/browser/layout.rs`, now pass `rustfmt --check`; all new files (`xtask/src/adversarial.rs`, `tools/hostfuzz`, `fuzz/`) and `kernel/src/process/sandbox.rs` also pass. Remaining formatting debt is recorded rather than hidden.

## 9. Continuous gates

| Command | Blocks regressions in |
| --- | --- |
| `cargo xtask adversarial --tcg --mem 1024` | Host tests, deterministic hostile-input fuzzing, guest sandbox/stress suite |
| `cargo xtask browser --tcg --mem 1024` | Real Ring 3 browser, content-process sandbox marker, denied `snarf()`, HTML/CSS/SVG/JS/PNG/TLS behavior |
| `cargo xtask security --tcg --mem 1024` | Host tests, 70 C pointer/signal/containment checks, seven SMP/hardware variants, TLB barriers, panic probes |
| `cargo xtask firefox-foundation --tcg --mem 1024` | `ff-sandbox`/`ff-stress` kernel policy, process isolation, quotas; `ff-mitigations` KASLR/ASLR, canary abort and RELRO fault |
| `cargo xtask ctest --tcg --mem 1024` | Syscall/pointer/fault containment, malformed ELFs, low memory, persistence |
| `cargo xtask gui-fault` / `disk-fault` | Fault injection and recovery |
| `cargo xtask lint` | Undocumented unsafe blocks and formatting/clippy rules |

`cargo xtask adversarial` is the fast, always-run gate for a hostile-input
change. `security` and `browser` are the full evidence gates and are intentionally
separate because they build large fixtures.

## 10. Residual risks and open work

Prioritised, in order:

1. **Disk quota for the content root (TIG-ADV-006).** Bound file count/bytes, or
   move the helper binary outside the writable root and mount the root as a
   disposable per-document directory.
2. **Rust canaries, loader-owned RELRO and kernel-image RELRO (new gaps).**
   Stable Rust emits no stack canary, so Rust userspace relies on memory safety
   and bounds checks. PIE/dynamic C executables, shared objects and the static
   interpreter keep RELRO with their loader: the kernel only protects images it
   relocates itself, and the in-process Tiger loader does not yet apply a RELRO
   policy (enabling `-z relro` on those lld links produced non-page-aligned LOAD
   segments, so it was deliberately not forced). The kernel links with readable `.rela.dyn`/`.dynamic` data and
   is not RELRO-protected after Limine applies relocations. These are recorded
   residuals of TIG-ADV-008's static/Rust enforcement, not silent claims.
3. **Global allocation exhaustion (TIG-ADV-009).** A reserved kernel pool or
   reclaim path would turn a fatal OOM into a recoverable `ENOMEM` for more
   callers; the sandbox quota already protects the browser path.
4. **Coverage-guided campaigns.** Install nightly + `cargo-fuzz`, run each target
   for a sustained campaign, commit the corpus and wire `cargo fuzz tmin`
   reproductions into `tools/hostfuzz/corpus`.
5. **Malicious-device fixture.** QEMU cannot inject hostile NVMe `DSTRD` or xHCI
   capability offsets; a unit-testable device model or IOMMU is the next step.
6. **Browser protocol semantic fuzzing.** The parser is fuzzed; applying random
   operations to a live `Document`/layout is only covered by fixtures. A
   stateful target that drives `apply_js_ops` without a shell is the next layer.

TIG-ADV-005, TIG-ADV-008 and TIG-ADV-014 are closed: the origin model is
enforced at the fetch/response and content-process boundary, the same
image-provenance model makes cross-origin canvas reads fail with
`SecurityError`, and the build/runtime layers now randomize the kernel and each
process while enforcing canaries and full RELRO on the static C/C++ build paths. The prior
browser-gate residuals (TIG-ADV-012 module resolve/fetch chunk collision,
TIG-ADV-013 block canvas dropped from layout) remain closed with unit
regressions. TIG-ADV-006 (content-root disk quota) and TIG-ADV-009 (kernel-wide
allocation exhaustion) remain OPEN with their severities unchanged; the new
Rust-canary/kernel-RELRO gap is recorded above. None was widened or hidden by
this pass.

## 11. Reproducing the confirmed browser defects

### SVG close-path hang (TIG-ADV-003)

```
<html><body><svg viewBox="0 0 100 100"><path d="M0 0 Z."/></svg></body></html>
```

Before the fix, `parse_path` saw `Z`, consumed no argument, found `.` (not a
command letter), and re-entered at the same offset forever. After the fix, a
command body that does not advance the parser breaks the loop; path data over
256 KiB is refused before allocation.

```
cargo test -p tiger-client-apps --lib close_path_followed_by_non_command_terminates
cargo run --release --manifest-path tools/hostfuzz/Cargo.toml -- --replay tools/hostfuzz/corpus/svg-close-hang.html
```

### JS helper confinement (TIG-ADV-001/002)

A page script calls the real shell primitive:

```js
console.log("sandbox-file-api=" + typeof snarf);
try { snarf("/bin/tiger-browser.elf"); console.log("sandbox-file-escape"); }
catch (e) { console.log("sandbox-file-denied"); }
```

The browser gate requires `sandbox-file-api=function`, `sandbox-file-denied`, no
`sandbox-file-escape`, the browser's `js sandbox root=/home/tiger/.tiger-browser`
marker and the kernel's `restricted root=/home/tiger/.tiger-browser` log. The
`ff-sandbox` child separately verifies the window syscall returns `EACCES` and
`SANDBOX_INFO` does not advertise `MAY_USE_WINDOW`.

### ES-module resolve / fetch-chunk collision (TIG-ADV-012)

Open the module fixture through the real browser:

```
cargo xtask browser --tcg --mem 1024
# fixture: http://10.0.2.2:8081/modules.html
```

Before the fix, `build/failures/1795911126-browserjsconsolemoduleth.log`
showed `main.js: dependency failed:
http://10.0.2.2:8081/modules/reexport.js` and then a 20 s module assertion
timeout. The module graph, fixture routes and content root were intact. The
collision was on the helper's stdin: `__ask("resolve", ...)` accepted any line
starting with `C`, but a streamed fetch body is `C|<request id>|<hex>`; a chunk
arriving while the resolve was blocked was returned as the resolve answer. The
reader now accepts `C|<value>` only for a canvas query and queues fetch chunks
for the main loop. The generated-driver regression is
`driver_does_not_consume_fetch_chunks_as_query_replies`; the full gate's module
assertions are the behavioral regression.

### Block canvas dropped from layout (TIG-ADV-013)

```
<html><body style="margin:0"><canvas data-probe=csolid width=140 height=50
 style="display:block;margin:5px 8px"></canvas></body></html>
```

`layout::collect` listed `img`, `input`, `button`, `select`, `textarea` and
`svg` as replaced atoms but not `canvas`, so a block canvas produced no paint
item and no `data-probe`. The gate reported `missing canvas probe csolid`.
Canvas is now a replaced atom and block-replaced margins are applied. The
regression is `block_canvas_is_a_replaced_atom_with_its_css_size`; the gate
asserts the `csolid`/`cscale` boxes and samples the rendered pixels.

### Full ASLR/KASLR, stack canaries and RELRO (TIG-ADV-008)

Before this fix the kernel was a fixed-address `ET_EXEC` at
`0xffffffff80000000`, the main stack, mmap arena, TLS slots and thread stacks
were at fixed windows, and every C build used `-fno-stack-protector -z norelro`.
The unrandomised ABI therefore gave a hostile page or executable predictable
targets, and an overflowing C frame had no runtime detection. The guest probe
shows all three layers now:

```
# boot log (the kernel base changes every boot)
INFO  boot: KASLR: kernel base 0xffffffffb0f1d000 physical 0x394cd000 slide 0x30f1d000
# ff-mitigations, a separate Ring 3 process started by c-ff-runner
ff-mitigations: layout stack=7ffffdafeef0 mmap=100022400000 tls=7e00097f0040 stack_ok=1 arena_ok=1 tls_ok=1
*** stack smashing detected ***
ff-mitigations: canary status_signal=6 status_exit=-1 PASS
ff-mitigations: relro write_attempt status_signal=11 status_exit=-1 PASS
ff-mitigations: PASS
```

What is enforced and where:

* **KASLR.** The kernel target uses `relocation-model=pic` and
  `code-model=kernel`; `kernel/build.rs` links it as `-pie`, and
  `kernel/linker.ld` gives it `PT_DYNAMIC`, `.dynamic` and `.rela.dyn`. The
  resulting image is `ET_DYN` with 3,317 `R_X86_64_RELATIVE` entries, all of
  which Limine applies. `boot/limine.conf` sets `kaslr: yes` and pins
  `randomise_hhdm_base: no` because the kernel's heap/MMIO/scratch windows are
  fixed upper-half ranges; randomizing the direct map was rejected at boot by
  `memory::layout::check_against_hhdm`. `kernel/src/main.rs` logs base, physical
  address and slide; the host gate rejects a missing line or a zero slide.
* **Per-process ASLR.** `memory::user::UserLayout` gives each new address space
  independent, page-aligned, nonzero slides for the main stack (1 MiB slots,
  128 MiB range), mmap arena (2 MiB slots, 1 GiB range), TLS window (64 KiB
  slots, 1 GiB range) and thread-stack window (1 MiB slots, 128 MiB range). The
  loader uses `layout().stack_top()`; `setup_tls` uses `tls_base(slot)`;
  `spawn_thread` uses `thread_stack_end(slot)`; `arena_start` starts at
  `arena_base()`. Fork copies the layout because the child must keep the
  parent's addresses; `exec` creates a fresh `AddressSpace` and therefore a
  fresh layout. `kernel/src/memory/selftest.rs::user_layout` asserts the bounds,
  alignment, non-overlap and at least 32 distinct stack layouts in 128 draws.
* **Stack canaries.** `xtask/src/cbuild.rs` compiles every C/C++/SDK
  translation unit with `-fstack-protector-strong` and
  `-mstack-protector-guard=global`. `userland/libc/src/compat.c` seeds the
  global guard from `getrandom` in `__tiger_init_stack_guard`, called from
  `__tiger_start` before dynamic linking and constructors; both the initializer
  and `__stack_chk_fail` are `no_stack_protector`, and initialization is
  one-shot so re-seeding cannot invalidate a saved frame. A smash aborts only
  the offending process (`SIGABRT`/134) and the kernel stays up.
* **RELRO.** Static/C links use `-z relro -z now`; `userland/linker.ld` and
  `userspace/linker.ld` page-align `.data.rel.ro` and `.got` so a protected
  range cannot take neighbouring writable data. `tiger-elf` parses
  `PT_GNU_RELRO`, requires it to lie inside a writable `PT_LOAD`, rounds it to
  pages, and rejects overflow/duplicate/out-of-range requests. After applying
  static-PIE relocations, `process::load_image` calls
  `AddressSpace::protect_static`, which sets the pages read-only without the
  user-`mprotect` dynamic-range requirement. Dynamic executables are skipped:
  their interpreter must bind and apply its own RELRO policy. Rust userspace
  uses an explicit `PT_GNU_RELRO` segment in `userspace/linker.ld` and
  `-zrelro -znow` from `userspace/build.rs`.

Reproduction:

```
cargo xtask firefox-foundation --tcg --mem 1024
cargo test -p tiger-elf relro_is_bounded_to_a_writable_load
# Negative control: remove -fstack-protector-strong from xtask/src/cbuild.rs
# COMMON_FLAGS and the canary child exits 0; remove -z relro/-z now and the
# relro child's write succeeds. Both make the corresponding mitigation check
# fail while the rest of the suite still runs.
```

Evidence kept in `build/adv008-browser-final2.log` (316 checks, 0 failed,
exit 0) and `build/adv008-adversarial-final2.log` (host tests, 99,969 fuzz
cases with no panic, foundation 30/30, exit 0). The adversarial log contains all
four mitigation checks as `[PASS]`, the real `*** stack smashing detected ***`
line, and no secret or guest file content.
Unit evidence: `cargo test -p tiger-elf` 19/19 including the RELRO bounds test;
`kernel/src/memory/selftest.rs` runs the layout boundary test on every boot.
