# TigerOS 0.8 networking

TigerOS speaks IPv4 on its own kernel. There is no host proxy and no Linux
network stack underneath the guest: the NIC is driven by a native virtio-mmio
compatible PCI driver, and Ethernet, ARP, IPv4, ICMP, UDP, TCP and DHCP are
processed by smoltcp 0.12 inside the TigerOS kernel. Applications use BSD-style
sockets exposed through ABI 1.2.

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
  descriptor table as `tiger_fd::Object::Socket`. The last descriptor close,
  `dup2` replacement or process exit queues the socket for teardown. Nothing
  from a network packet is trusted for lengths, offsets or flags.

## ABI 1.2 sockets

Numbers 73–88 are documented in `crates/tiger-protocol/src/abi.rs` and
`userland/libc/include/tiger/syscall.h`:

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

## Limits (explicit)

- IPv4 only. IPv6 is not implemented.
- HTTP only. TLS/HTTPS, certificate validation and a Wi-Fi manager are not
  implemented; the network indicator never claims Wi-Fi.
- `poll` covers sockets; it does not wait on pipes or console descriptors.
- `listen` accepts a backlog argument but uses the fixed socket table as the
  bound; there is no separate accept queue beyond smoltcp's listener.
- Networking is verified on one virtual CPU with TCG. SMP and bare-metal
  networking are not claimed.
- No persistent network configuration is written by the OS; a reboot obtains a
  new DHCP lease unless `/etc/network.conf` supplies static values.
- Packet captures are not committed; the serial log is the primary evidence.
