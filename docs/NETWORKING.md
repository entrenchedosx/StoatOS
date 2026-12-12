# Networking

StoatOS speaks IPv4 on its own kernel. There is no host proxy and no Linux
network stack underneath the guest: the NIC is driven by a native virtio-mmio
compatible PCI driver, and Ethernet, ARP, IPv4, ICMP, UDP, TCP and DHCP are
processed by smoltcp 0.12 inside the StoatOS kernel. Applications use BSD-style
sockets exposed through the socket calls in [ABI.md](ABI.md).

## Architecture

- `kernel/src/drivers/virtio_net.rs` — legacy virtio 1.0 PCI transport
  (`0x1af4:0x1000`), I/O BAR, two split virtqueues (queue 0 RX, queue 1 TX),
  RX pool of 64 × 2048-byte DMA buffers, 32 TX slots, interrupt-driven RX with
  MSI-X vector `0x51` (INTx fallback), TX completion reclamation, bounded
  counters and a device reset on drop. The QEMU harness selects this transport
  with `disable-modern=on`; a modern-only device is reported, not driven
  through an unimplemented transport.
- `kernel/src/net/mod.rs` — smoltcp interface and socket table. The interface is
  polled from the desktop idle task (`process::housekeeping`) and after socket
  calls; there is no network worker thread and no busy loop. The poll is a few
  atomic loads when idle.
- `kernel/src/net/dns.rs` — a bounded DNS query encoder and response parser
  (compression pointers, bounds checks, A records), with a small TTL cache.
- DHCP is the default configuration. `/etc/network.conf` supports the fallback
  keys `ip=`, `gateway=`, `dns=`, `dns_port=` and `dhcp=on|off`; QEMU-specific
  addresses are not compiled into the stack.
- Socket objects live in a kernel table and are referenced from the per-process
  descriptor table as `stoat_fd::Object::Socket`. The last descriptor close,
  `dup2` replacement or process exit queues the socket for teardown. Nothing
  from a network packet is trusted for lengths, offsets or flags.

## Socket ABI

Numbers 73–88 are documented in `crates/stoat-protocol/src/abi.rs` and
`userland/libc/include/stoat/syscall.h`:

| Call | Number | Notes |
| --- | ---: | --- |
| `socket` | 73 | `AF_INET`, `SOCK_STREAM`, `SOCK_DGRAM`, `IPPROTO_TCP/UDP/ICMP` |
| `bind` | 74 | `sockaddr_in`, 16 bytes |
| `connect` | 75 | block, timeout, or `EINPROGRESS` for nonblocking |
| `listen` / `accept` | 76 / 77 | TCP listeners; blocking accept restarts |
| `send` / `recv` | 78 / 79 | stream or datagram on a connected socket |
| `sendto` / `recvfrom` | 80 / 81 | fourth argument is a `sockaddr_in` pointer |
| `shutdown` | 82 | `SHUT_RD`, `SHUT_WR`, `SHUT_RDWR` |
| `getsockname` / `getpeername` | 83 / 84 | 16-byte address result |
| `setsockopt` | 85 | `SO_RCVTIMEO`, `SO_SNDTIMEO`, `SO_REUSEADDR` |
| `poll` | 86 | up to 32 socket descriptors |
| `resolve` | 87 | A-record lookup, four-byte result |
| `net_info` | 88 | human-readable interface and counter report |
| `getsockopt` | 127 | ABI 1.19: `SO_ERROR` reports and clears the pending socket error |

`GETSOCKOPT` (127, ABI 1.19) exists because a portable runtime cannot finish a
nonblocking connect without `SO_ERROR`: Mozilla NSPR polls a connecting socket,
then asks `getsockopt(SO_ERROR)` whether the connect succeeded. Only
`SOL_SOCKET`/`SO_ERROR` is implemented; every other option reports
`EOPNOTSUPP` instead of a fabricated value. `SETSOCKOPT` with `SO_ERROR` stays
`EINVAL`, as POSIX defines no such set. See `docs/ABI.md`.

The trap carries four arguments, so the kernel form of `sendto` and `recvfrom`
is `(fd, buffer, length, sockaddr_in*)`; the libc wrapper rejects unsupported
flags. `setsockopt` reads the 16-byte `timeval`/wire timeout. `net_info`
returns the number of bytes written so `ip` and `nettest` can print the report.

Blocking calls set the task to `NetWait` and are restarted after progress or a
deadline, so a blocked socket does not hold the scheduler lock or a kernel
continuation. Nonblocking descriptors return `EAGAIN`/`EINPROGRESS`.

## Native applications

- `ping [address]` — ICMP echo, three requests, real RTT.
- `ip [addr|route|link]` — kernel interface state, gateway, DNS, counters.
- `nslookup [name]` — DNS A record through the kernel resolver.
- `httpget http://host[:port]/path [file]` — HTTP/1.1 over native TCP, writes
  the body to stdout or a VFS file and prints status, length and FNV-1a hash.
- `nettest` — automated guest-side ICMP, DNS and HTTP checks used by
  `cargo xtask nettest`.
- Mozilla NSPR's own TCP/UDP/DNS code runs over this stack; see `docs/NSPR.md`.

The C library adds `<sys/socket.h>`, `<netinet/in.h>`, `<arpa/inet.h>`,
`<netdb.h>` and `<poll.h>`. `gethostbyname` is the intentionally limited,
non-thread-safe resolver (one A record, static result) that POSIX permits.

## Verification

`cargo xtask nettest --tcg` builds an image containing the C network programs,
starts a host HTTP server on `127.0.0.1:8080`, boots QEMU with
`-netdev user,id=net0` and `virtio-net-pci,disable-modern=on`, and waits for the
guest's own `nettest` output. The guest reaches the host through QEMU's gateway
`10.0.2.2`. A passing run prints:

```
nettest: PASS icmp ...
nettest: PASS dns example.com=...
nettest: PASS http status=200 ...
nettest: SUMMARY fail=0
nettest: DONE
```

The harness also checks that the host server received a request, so a host-side
request alone cannot pass the test. Evidence is written to
`build/nettest/serial.log` and `build/nettest/result.txt`.

### Resolver behaviour and the local DNS fixture (2.3.2)

`nettest` resolves `example.com` through QEMU's DNS proxy and the host's own resolver, which that test does not
control; a lookup there sometimes timed out. That check is now labelled **external and optional**: a timeout is
reported as `UNAVAILABLE` (not a guest failure) unless `STOATOS_REQUIRE_EXTERNAL_DNS=1`, and any other error still
fails. Resolver correctness is tested deterministically by `cargo xtask dnstest`: a UDP server on the host loopback
plays the resolver (the guest has a static address and `dns=10.0.2.2`, `dns_port=<fixture port>` in
`/etc/network.conf`), the guest program `c-dnstest` resolves 12 scripted names, and both sides are compared. No
public network is involved.

What the guest resolver does, as tested (27 checks, `build/validation/dnstest/results.txt`):

| Name | Fixture behaviour | Guest result | Fixture saw |
| --- | --- | --- | --- |
| `ok.test` | answers `192.0.2.10` | address, 171 ms; the second lookup is served from the guest cache in 0 ms | 1 query |
| `nx.test` | NXDOMAIN | `ENOENT` | 1 |
| `noanswer.test` | NOERROR, no records | `ENOENT` | 1 |
| `servfail.test` / `refused.test` | rcode 2 / 5 | `EIO` / `ECONNREFUSED` | 1 each |
| `bad.test` | right id, truncated body | `EIO` at once | 1 |
| `wrongid.test` | a reply with another id (and a wrong address), then the real one | the real address; the stray is ignored | 1 |
| `slow.test` | answers after 700 ms | address after 704 ms, no retry | 1 |
| `late.test` | answers after 2100 ms | address after 2098 ms (the retry was sent, the first reply still counts) | 2 |
| `lose1.test` / `lose2.test` | drops the first 1 / 2 queries | address after 1.5 s / 3.0 s | 2 / 3 |
| `dead.test` | never answers | `ETIMEDOUT` after 4510 ms | exactly 3 |

Before 2.3.2 the resolver sent one query and gave up after 2 s: a lost query or a slow upstream failed the lookup,
a reply carrying another query's id ended it with `EIO`, a datagram from a source other than the configured server
was accepted, and NXDOMAIN was reported as `ECONNREFUSED`. It now sends the same query up to 3 times (1.5 s apart,
inside the 5 s the `RESOLVE` system call waits; `dns::next_step`), ignores replies with another id and datagrams from
any source but the configured server, and maps NXDOMAIN to `ENOENT`, REFUSED to `ECONNREFUSED` and other server
errors to `EIO`. Mutation check: with the attempt count set to 1, 8 of the 27 checks fail (`late`, `lose1`, `lose2`,
`dead`). Unit tests for the retry schedule and the reply classification are in `kernel/src/net/dns.rs`.

Not tested end to end: a forged reply from another *source address or port* (QEMU's user network only forwards
replies of flows the guest opened, so the fixture cannot inject one); that check is by code reading only.

## Limits (explicit)

- IPv4 only. IPv6 is not implemented.
- The kernel socket API provides no TLS. Stoat Browser implements HTTPS with
  certificate validation in its own userspace rustls process
  ([BROWSER.md](BROWSER.md)); that is not a general TLS API and is not Mozilla NSS
  TLS. A generic TLS service, a certificate trust store for arbitrary
  applications and a Wi-Fi manager are not implemented; the network indicator
  never claims Wi-Fi.
- `poll` and `epoll` cover consoles, files, directories, pipes, sockets and event counters.
- A listener owns four sockets on its local port and an accept queue of four
  completed connections. A socket is readable only when that queue is
  non-empty; an idle listener no longer reports `POLLIN`. The backlog argument
  to `listen` is accepted but not used to size the queue, and a connection that
  completes when the queue is full is dropped.
- Networking is verified on one virtual CPU with TCG. SMP and bare-metal
  networking are not claimed.
- No persistent network configuration is written by the OS; a reboot obtains a
  new DHCP lease unless `/etc/network.conf` supplies static values.
- Packet captures are not committed; the serial log is the primary evidence.
