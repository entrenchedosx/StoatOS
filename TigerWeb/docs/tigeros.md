# TigerOS integration requirements

TigerWeb 0.2 was developed on a host OS but is structured so the engine does not
depend on it. This document lists what TigerOS must provide before the native
browser can run, and the order in which to integrate it.

TigerOS was **not modified** during this milestone. Nothing here should be read
as a claim that these capabilities already exist in TigerOS.

## Capability checklist

`tigerweb_platform::required_tigeros_capabilities()` encodes this list:

| Capability | Required | Used by |
|------------|----------|---------|
| Monotonic clock | Yes | timeouts, UI timing, diagnostics |
| Sleep/yield | Yes | event loop, timeouts |
| Read-only filesystem | Yes (for `file:` pages) | `FileSystem` |
| TCP sockets | Yes | `tigerweb-net::Transport` |
| DNS resolution | Yes | HTTP(S) loading |
| TLS client with trusted roots | Yes | HTTPS and certificate verification |
| Linear RGBA framebuffer | Yes | `GraphicsDevice` |
| Keyboard input | Yes | address bar, scrolling |
| Mouse input | Yes | clicks, wheel scrolling |
| Heap allocator | Yes | all engine crates |
| Threads or cooperative tasks | Yes | asynchronous page and subresource loading |

If any of these is missing, the browser can still be built as a library but
cannot provide the milestone's usable browsing experience.

## Platform traits

The engine talks only to these interfaces:

### `Clock`

```rust
pub trait Clock: Send + Sync {
    fn monotonic_millis(&self) -> u64;
    fn sleep(&self, duration: Duration);
}
```

TigerOS should implement this over its monotonic timer and scheduler. Timeouts
in `tigerweb-net` currently use socket-level timeouts, so the OS socket API must
support equivalent behavior.

### `FileSystem`

```rust
pub trait FileSystem: Send + Sync {
    fn read(&self, path: &Path, max_bytes: usize) -> Result<Vec<u8>, PlatformError>;
}
```

The VFS adapter must enforce the byte ceiling and reject paths outside the
browser's allowed roots. `HostFileSystem::sandboxed(root)` demonstrates
canonicalisation and escape rejection for a host VFS; TigerOS should map
`file:` URLs through its own namespace rather than reuse host path rules.

### `GraphicsDevice`

```rust
pub trait GraphicsDevice {
    fn size(&self) -> (u32, u32);
    fn present_rgba(&mut self, width: u32, height: u32, pixels: &[u8])
        -> Result<(), PlatformError>;
}
```

The surface is row-major RGBA8, top-left origin, no padding between rows. The
rasterizer already produces this format. A TigerOS framebuffer with a different
pixel format needs a conversion/present adapter, not engine changes.

### `InputSource`

`InputEvent` covers key down/up, mouse move/down/up, wheel, resize and close;
`Key` enumerates characters and navigation keys. The desktop app currently maps
minifb events directly instead of implementing this trait, but the event model
is the intended porting target.

### `TaskSpawner`

```rust
pub trait TaskSpawner: Send + Sync {
    fn spawn(&self, task: Box<dyn FnOnce() + Send>) -> Result<(), PlatformError>;
}
```

The host uses one thread per task. On TigerOS, map this to the native task
system. The engine's `load_async` convenience currently calls
`std::thread::Builder`; the portable path is for the application to spawn
`Engine::load` through the platform spawner and deliver the result to the UI.

### `Transport`

```rust
pub trait Transport: Send + Sync {
    fn open(&self, host: &str, port: u16, tls: bool,
            connect_timeout: Duration, read_timeout: Duration)
        -> Result<Box<dyn Connection>, NetError>;
}
```

`Connection` is any `Read + Write + Send` byte stream. A TigerOS transport must
provide non-blocking or timeout-capable TCP and a TLS client that performs
certificate-chain and hostname verification. There is no plaintext fallback for
failed TLS and no API to disable verification.

## Required TLS properties

A TigerOS TLS implementation is only acceptable if it provides:

- a curated trust store with a mechanism to update roots;
- certificate-chain validation to a trusted root;
- hostname/SAN verification (including IP literals and IPv6);
- modern protocol versions and cipher suites;
- no anonymous or NULL ciphers and no verification bypass;
- clear distinction between handshake, certificate and I/O failures;
- entropy suitable for key exchange;
- bounded handshake and record sizes.

`rustls` on the host is the reference behavior. A TigerOS port may reuse rustls
if its `ring` crypto backend and platform entropy source are available; using a
different TLS stack requires equivalent verification tests, including negative
tests for wrong hostnames and untrusted chains.

## Porting order

1. **Allocator and core library support.** The workspace must build for the
   TigerOS target with `std`-equivalent facilities, or the platform crates need
   `no_std` variants. Decide this before porting the rest.
2. **Clock, task spawner, logging.** Get deterministic time and cooperative
   execution working; these unblock the loading pipeline.
3. **Filesystem.** Implement a sandboxed read-only `FileSystem` and map
   `file:` URLs to the TigerOS namespace.
4. **TCP/DNS and TLS transport.** Implement `Transport` and run the loopback and
   live-HTTPS tests against it. Do not proceed with a verification bypass.
5. **Graphics and input.** Implement `GraphicsDevice` over the framebuffer and
   `InputSource` over the window manager, then port the desktop shell's event
   loop and chrome composition.
6. **Window shell.** Keep the engine API unchanged; only the host app should
   need TigerOS-specific code.
7. **Packaging and updates.** Ship the TLS root store, browser resources and
   update mechanism with integrity verification.

## Host-specific code today

| Concern | Host implementation | Location |
|---------|---------------------|----------|
| TCP/TLS | `std::net::TcpStream`, rustls | `crates/tigerweb-net/src/transport.rs` |
| Filesystem | `std::fs` with optional sandbox | `crates/tigerweb-platform/src/lib.rs` |
| Clock | `std::time::Instant` | `crates/tigerweb-platform/src/lib.rs` |
| Tasks | one thread per document load; scoped resource worker pool (max four) | `crates/tigerweb-platform/src/lib.rs`, `src/engine.rs` |
| Window/input | minifb | `apps/tigerweb-desktop` |
| PNG decode | `png` crate in the root engine facade | `src/engine.rs` |
| PNG output | example-only encoder | `examples/render_page.rs` |

No engine crate imports `minifb`, `std::net`, `std::fs`, `std::thread` or
`std::time` for host-specific behavior except through these adapters. The root
facade uses the documented `load_async` convenience and a scoped four-thread
subresource pool; a TigerOS port must either provide host threads or replace
that pool with its native task primitive. `std` itself is still used throughout
for allocation and collections; a `no_std`/alloc port is future work.

## Open questions for TigerOS

- Does TigerOS expose a stable framebuffer with a known pixel format and
  double-buffering, or must TigerWeb composite into a shared surface?
- Are sockets blocking with timeouts, or async? How are DNS failures surfaced?
- Where does the TLS trust store live, and how is it updated securely?
- What is the native task/thread primitive and cancellation model?
- What memory quotas exist per process/task, and how should the browser react to
  allocation pressure?
- Will there be a compositor/window protocol, or does the browser own the
  display?
- How are fonts supplied? The bundled bitmap font is a placeholder, not a
  TigerOS text system.

## Non-goals

- No Linux compatibility layer is being used as a shortcut for the TigerOS port.
- No TigerOS kernel or system component is modified by this repository.
- No claim is made that the host minifb shell is the final TigerOS UI.
