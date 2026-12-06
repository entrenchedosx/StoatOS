//! The StoatOS network stack.
//!
//! smoltcp runs in the kernel over [`VirtioNet`]. We own the device, the
//! interface configuration, every socket buffer and the poll loop; nothing is
//! handed to a host service. Frames are polled from the desktop task (the
//! system's idle loop) and from socket system calls, so there is no network
//! worker process and no busy loop: with no traffic the poll is a handful of
//! atomic loads and the CPU halts.
//!
//! Sockets are kernel objects referred to by a packed id from a per-process
//! descriptor (`stoat_fd::Object::Socket`). Blocking is decided in
//! `process::net`: a call that cannot progress marks its task and returns
//! `EAGAIN`, and the system call is restarted when the stack reports progress.

pub mod dns;

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use smoltcp::iface::{Config as IfaceConfig, Interface, PollResult, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::{dhcpv4, icmp, tcp, udp};
use smoltcp::time::Instant;
use smoltcp::wire::{EthernetAddress, HardwareAddress, IpAddress, IpCidr, IpEndpoint, IpListenEndpoint, Ipv4Address, Ipv4Cidr};

use crate::drivers::virtio_net::{self, VirtioNet};
use crate::sync::Once;
use stoat_protocol::abi::errno::*;

const MAX_SOCKETS: usize = 32;
// Per-direction TCP socket buffer, and therefore the advertised receive
// window. 8 KiB capped a single stream at roughly 8 KiB per round trip, which
// made a real page's HTML crawl even when the link was fast. 32 KiB is a 4x
// larger window at a modest per-socket cost; sockets are allocated only when
// an application creates one.
const TCP_BUFFER: usize = 32 * 1024;
/// Listening sockets owned by one listener, and therefore the number of
/// connections that can finish their handshake before the application calls
/// `accept`. smoltcp completes one handshake per listening socket, so the
/// depth comes from owning several sockets on the same local port (which
/// smoltcp explicitly supports for acceptor loops) rather than from a private
/// imitation of its state machine.
const TCP_BACKLOG: usize = 4;
const UDP_METADATA: usize = 8;
const UDP_PAYLOAD: usize = 8 * 1536;
const ICMP_METADATA: usize = 8;
const ICMP_PAYLOAD: usize = 8 * 1536;
const DNS_CACHE: usize = 8;
const DNS_ERROR_HOLD_MS: u64 = 1_000;
const GOAL_ADDRESS: u8 = 2; // AF_INET
const SOCK_STREAM: u64 = 1;
const SOCK_DGRAM: u64 = 2;
const SOCK_RAW: u64 = 3;
const IPPROTO_ICMP: u64 = 1;
const IPPROTO_TCP: u64 = 6;
const IPPROTO_UDP: u64 = 17;

static NET: Once<crate::sync::SpinLock<Option<Network>>> = Once::new();

/// Interface state shown by `ip`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkState {
    Disconnected,
    Configuring,
    Connected,
}

impl LinkState {
    pub fn name(self) -> &'static str {
        match self {
            Self::Disconnected => "disconnected",
            Self::Configuring => "configuring",
            Self::Connected => "connected",
        }
    }
}

struct NetDevice {
    inner: RefCell<VirtioNet>,
}

impl NetDevice {
    fn link_up(&self) -> bool {
        self.inner.borrow_mut().link_up()
    }
}

struct NetRxToken {
    bytes: [u8; virtio_net::MAX_FRAME],
    length: usize,
}

impl RxToken for NetRxToken {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, consume: F) -> R {
        consume(&self.bytes[..self.length])
    }
}

struct NetTxToken<'a> {
    device: &'a RefCell<VirtioNet>,
}

impl TxToken for NetTxToken<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, length: usize, fill: F) -> R {
        let mut device = self.device.borrow_mut();
        let mut fill = Some(fill);
        let mut result = None;
        let sent = device.transmit_with(length, |buffer| {
            result = Some((fill.take().expect("fill used once"))(buffer));
        });
        if sent {
            result.expect("transmit closure did not run")
        } else {
            // The token was issued when a slot was free; a frame that cannot
            // be sent is dropped rather than stalling the stack. Give the
            // caller a scratch buffer so smoltcp can keep its own state
            // consistent.
            let mut scratch = [0u8; virtio_net::MAX_FRAME];
            let taken = length.min(scratch.len());
            (fill.take().expect("fill used once"))(&mut scratch[..taken])
        }
    }
}

impl Device for NetDevice {
    type RxToken<'a> = NetRxToken;
    type TxToken<'a> = NetTxToken<'a>;

    fn receive(&mut self, _timestamp: Instant) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
        // The driver validates every completion. A malformed one is dropped
        // and counted; try the next used entry instead of panicking the kernel
        // on packet data the device or a stale ring produced.
        let mut bytes = [0u8; virtio_net::MAX_FRAME];
        let mut length = 0;
        {
            let mut device = self.inner.borrow_mut();
            for _ in 0..8 {
                if let Some(copied) = device.receive_frame(|frame| {
                    let copied = frame.len().min(virtio_net::MAX_FRAME);
                    bytes[..copied].copy_from_slice(&frame[..copied]);
                    copied
                }) {
                    length = copied;
                    break;
                }
            }
        }
        if length == 0 {
            return None;
        }
        Some((NetRxToken { bytes, length }, NetTxToken { device: &self.inner }))
    }

    fn transmit(&mut self, _timestamp: Instant) -> Option<Self::TxToken<'_>> {
        if !self.inner.borrow_mut().has_transmit_space() {
            return None;
        }
        Some(NetTxToken { device: &self.inner })
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ethernet;
        caps.max_transmission_unit = virtio_net::MAX_FRAME;
        caps.max_burst_size = Some(1);
        caps
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SocketKind {
    Tcp,
    Udp,
    Icmp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SocketState {
    Open,
    Listening,
    Connecting,
    Connected,
    Closed,
}

/// A connection the stack finished accepting but the application has not
/// taken with `accept` yet.
#[derive(Clone, Copy)]
struct PendingAccept {
    handle: SocketHandle,
    peer: IpEndpoint,
}

struct SocketEntry {
    kind: SocketKind,
    handle: SocketHandle,
    state: SocketState,
    local_port: u16,
    peer: Option<IpEndpoint>,
    /// Default destination for a connected UDP/ICMP socket.
    connected_peer: Option<IpEndpoint>,
    rx_timeout_ms: u64,
    tx_timeout_ms: u64,
    error: i64,
    /// Additional sockets listening on `local_port`. `handle` is the first of
    /// `TCP_BACKLOG` listeners; the rest are here. They only exist for a
    /// listening TCP entry.
    spares: [Option<SocketHandle>; TCP_BACKLOG - 1],
    /// Completed connections waiting for `accept`, oldest first. A listener is
    /// readable exactly when this queue is non-empty; LISTEN alone is not
    /// readiness.
    pending: [Option<PendingAccept>; TCP_BACKLOG],
}

/// A fresh socket listening on `port`, used for the primary listener, its
/// spares, and the replacement that takes over a slot whose handshake
/// completed.
fn listen_socket(port: u16) -> Result<tcp::Socket<'static>, i64> {
    // Allocated here rather than through the shared socket constructor so the
    // listener path depends only on its own buffers, never on the placeholder
    // socket an entry is created with.
    let mut receive = Vec::new();
    receive.try_reserve_exact(TCP_BUFFER).map_err(|_| ENOMEM)?;
    receive.resize(TCP_BUFFER, 0);
    let mut transmit = Vec::new();
    transmit.try_reserve_exact(TCP_BUFFER).map_err(|_| ENOMEM)?;
    transmit.resize(TCP_BUFFER, 0);
    let mut socket = tcp::Socket::new(tcp::SocketBuffer::new(receive), tcp::SocketBuffer::new(transmit));
    socket.listen(port).map_err(|_| EADDRINUSE)?;
    Ok(socket)
}

struct ConfigState {
    ip: Option<Ipv4Cidr>,
    gateway: Option<Ipv4Address>,
    dns: [Option<Ipv4Address>; 2],
    dns_port: u16,
    dhcp: bool,
    static_config: bool,
}

impl Default for ConfigState {
    fn default() -> Self {
        Self { ip: None, gateway: None, dns: [None; 2], dns_port: 53, dhcp: false, static_config: false }
    }
}

struct DnsCacheEntry {
    name: [u8; dns::MAX_NAME + 1],
    name_len: usize,
    address: [u8; 4],
    expires_ms: u64,
}

struct DnsPending {
    id: u16,
    name: [u8; dns::MAX_NAME + 1],
    name_len: usize,
    handle: SocketHandle,
    /// When the latest transmission was sent.
    started_ms: u64,
    /// Transmissions so far (the first is attempt 1).
    sends: u8,
}

struct DnsState {
    cache: [Option<DnsCacheEntry>; DNS_CACHE],
    pending: Option<DnsPending>,
    last_error: Option<(i64, u64)>,
    /// Per-boot state for transaction ids and source ports. It is seeded from the kernel CSPRNG
    /// when that is ready and from boot timing otherwise, so it is never a fixed compile-time
    /// sequence that an off-path attacker can predict from a previous boot.
    random: u64,
}

impl DnsState {
    fn new() -> Self {
        let mut bytes = [0u8; 8];
        let mut seed = if crate::random::fill(&mut bytes).is_ok() {
            u64::from_le_bytes(bytes)
        } else {
            crate::time::tsc_now() ^ crate::time::uptime_ms() ^ (&bytes as *const _ as u64)
        };
        if seed == 0 {
            seed = 0x9e37_79b9_7f4a_7c15;
        }
        Self { cache: core::array::from_fn(|_| None), pending: None, last_error: None, random: seed }
    }

    /// SplitMix64: cheap, non-repeating output for DNS ids and source ports. This is not used as a
    /// cryptographic primitive on its own; its state starts from the kernel CSPRNG per boot.
    fn next_random(&mut self) -> u64 {
        self.random = self.random.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.random;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }
}

struct Network {
    device: NetDevice,
    iface: Interface,
    sockets: SocketSet<'static>,
    dhcp_handle: Option<SocketHandle>,
    entries: [Option<SocketEntry>; MAX_SOCKETS],
    generations: [u32; MAX_SOCKETS],
    config: ConfigState,
    dns: DnsState,
    next_port: u16,
    mac: [u8; 6],
    link_up: bool,
    dhcp_lease: bool,
    lease_seconds: u32,
    /// Next time the interface is polled while no application socket exists.
    /// DHCP and link state only need second-scale service in that state; while
    /// a socket exists the stack is polled on every pass for latency.
    next_idle_poll_ms: u64,
}

impl Network {
    fn new(device: VirtioNet, mac: [u8; 6]) -> Self {
        let mut net_device = NetDevice { inner: RefCell::new(device) };
        let mut config = IfaceConfig::new(HardwareAddress::Ethernet(EthernetAddress(mac)));
        config.random_seed = crate::time::tsc_now() ^ crate::time::uptime_ms();
        let now = instant();
        let iface = Interface::new(config, &mut net_device, now);
        Self {
            device: net_device,
            iface,
            sockets: SocketSet::new(Vec::new()),
            dhcp_handle: None,
            entries: core::array::from_fn(|_| None),
            generations: [0; MAX_SOCKETS],
            config: ConfigState::default(),
            dns: DnsState::new(),
            next_port: 49152,
            mac,
            link_up: true,
            dhcp_lease: false,
            lease_seconds: 0,
            next_idle_poll_ms: 0,
        }
    }

    fn ephemeral_port(&mut self) -> u16 {
        loop {
            let port = self.next_port;
            self.next_port = if self.next_port == 65535 { 49152 } else { self.next_port + 1 };
            if !self.entries.iter().flatten().any(|entry| entry.local_port == port && entry.state != SocketState::Closed) {
                return port;
            }
        }
    }

    /// Reads optional `/etc/network.conf`. A static address there disables
    /// DHCP unless the file explicitly asks for it; without the file the
    /// interface starts DHCP.
    fn configure(&mut self) {
        let text = crate::fs::with(|vfs| vfs.read_to_string("/etc/network.conf")).ok();
        let mut static_ip = None;
        let mut gateway = None;
        let mut dns = None;
        let mut dns_port = 53u16;
        let mut want_dhcp = None;
        if let Some(text) = text {
            for line in text.lines() {
                let line = line.split('#').next().unwrap_or("").trim();
                let Some((key, value)) = line.split_once('=') else { continue };
                let (key, value) = (key.trim(), value.trim());
                match key {
                    "ip" | "address" => {
                        if let Some((address, prefix)) = value.split_once('/')
                            && let (Some(address), Ok(prefix)) = (parse_ipv4(address), prefix.parse::<u8>())
                        {
                            static_ip = Some(Ipv4Cidr::new(address, prefix.min(32)));
                        }
                    }
                    "gateway" | "router" => gateway = parse_ipv4(value),
                    "dns" => dns = value.split(',').next().and_then(parse_ipv4),
                    "dns_port" => dns_port = value.parse().unwrap_or(53),
                    "dhcp" => want_dhcp = Some(matches!(value, "on" | "yes" | "true" | "1")),
                    _ => {}
                }
            }
        }
        self.config.dns_port = dns_port;
        if let Some(cidr) = static_ip {
            let use_dhcp = want_dhcp.unwrap_or(false);
            if !use_dhcp {
                self.config.static_config = true;
                self.config.dhcp = false;
                self.apply_address(cidr);
                if let Some(gateway) = gateway {
                    self.config.gateway = Some(gateway);
                    let _ = self.iface.routes_mut().add_default_ipv4_route(gateway);
                }
                if let Some(server) = dns {
                    self.config.dns[0] = Some(server);
                }
                crate::log::info!("net", "static configuration {}/{}", cidr.address(), cidr.prefix_len());
                return;
            }
        }
        // DHCP is the default, and also the fallback when a static address is
        // present but the file asks for DHCP.
        let socket = dhcpv4::Socket::new();
        self.dhcp_handle = Some(self.sockets.add(socket));
        self.config.dhcp = true;
        crate::log::info!(
            "net",
            "DHCP started on {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            self.mac[0],
            self.mac[1],
            self.mac[2],
            self.mac[3],
            self.mac[4],
            self.mac[5]
        );
    }

    fn apply_address(&mut self, cidr: Ipv4Cidr) {
        self.config.ip = Some(cidr);
        self.iface.update_ip_addrs(|addresses| {
            addresses.clear();
            let _ = addresses.push(IpCidr::Ipv4(cidr));
        });
    }

    fn clear_address(&mut self) {
        self.config.ip = None;
        self.iface.update_ip_addrs(|addresses| addresses.clear());
        let _ = self.iface.routes_mut().remove_default_ipv4_route();
        self.config.gateway = None;
        self.config.dns = [None; 2];
    }

    fn dhcp_tick(&mut self) {
        let Some(handle) = self.dhcp_handle else { return };
        let mut configured = None;
        let mut deconfigured = false;
        {
            let socket = self.sockets.get_mut::<dhcpv4::Socket>(handle);
            while let Some(event) = socket.poll() {
                match event {
                    dhcpv4::Event::Configured(config) => {
                        let dns: Vec<Ipv4Address> = config.dns_servers.iter().copied().collect();
                        configured = Some((config.address, config.router, dns));
                    }
                    dhcpv4::Event::Deconfigured => deconfigured = true,
                }
            }
        }
        if let Some((cidr, router, dns)) = configured {
            self.apply_address(cidr);
            self.config.gateway = router;
            match router {
                Some(router) => {
                    let _ = self.iface.routes_mut().add_default_ipv4_route(router);
                }
                None => {
                    let _ = self.iface.routes_mut().remove_default_ipv4_route();
                }
            }
            self.config.dns[0] = dns.first().copied();
            self.config.dns[1] = dns.get(1).copied();
            self.config.dhcp = true;
            self.dhcp_lease = true;
            // smoltcp's DHCP socket polls again when the lease needs renewing;
            // this is the informational lease length reported by `ip`.
            self.lease_seconds = 3600;
            crate::log::info!(
                "net",
                "DHCP lease {}/{} gateway {} dns {}",
                cidr.address(),
                cidr.prefix_len(),
                router.map_or_else(|| String::from("none"), |address| format!("{address}")),
                self.config.dns[0].map_or_else(|| String::from("none"), |address| format!("{address}"))
            );
        }
        if deconfigured {
            self.clear_address();
            self.dhcp_lease = false;
            crate::log::warn!("net", "DHCP lease lost");
        }
    }

    fn state(&self) -> LinkState {
        if !self.link_up {
            LinkState::Disconnected
        } else if self.config.ip.is_some() {
            LinkState::Connected
        } else {
            LinkState::Configuring
        }
    }

    /// Runs the stack once. Returns whether socket state may have changed.
    fn tick(&mut self) -> bool {
        // No application socket can observe this poll. Keep DHCP renewals and
        // link state moving on a timer instead of walking the interface at the
        // desktop's full wake rate; one user socket restores per-pass polling.
        if self.entries.iter().all(Option::is_none) {
            let now_ms = crate::time::uptime_ms();
            if now_ms < self.next_idle_poll_ms {
                return false;
            }
            self.next_idle_poll_ms = now_ms + if self.dhcp_lease { 1_000 } else { 100 };
        }
        let now = instant();
        let before = virtio_net::stats();
        let result = self.iface.poll(now, &mut self.device, &mut self.sockets);
        self.link_up = self.device.link_up();
        self.dhcp_tick();
        let dns = self.dns_tick();
        let accepted = self.refresh_states();
        let after = virtio_net::stats();
        result == PollResult::SocketStateChanged
            || dns
            || accepted
            || before.rx_frames != after.rx_frames
            || before.tx_frames != after.tx_frames
    }

    /// Reconciles kernel entries with smoltcp's states. Returns true when a
    /// listening entry gained a connection the application can accept, which
    /// is what wakes a task blocked in `accept`.
    fn refresh_states(&mut self) -> bool {
        let mut accept_ready = false;
        for entry in self.entries.iter_mut().flatten() {
            if entry.kind != SocketKind::Tcp {
                continue;
            }
            if entry.state == SocketState::Listening {
                let mut completed = false;
                // Every listening socket on this port may complete one
                // handshake. Move completed ones onto the accept queue and
                // put a fresh listener in their place, so the port keeps
                // accepting while the application drains the queue.
                for slot in 0..TCP_BACKLOG {
                    let handle = if slot == 0 {
                        entry.handle
                    } else {
                        match entry.spares[slot - 1] {
                            Some(handle) => handle,
                            None => continue,
                        }
                    };
                    let state = self.sockets.get_mut::<tcp::Socket>(handle).state();
                    if state == tcp::State::Closed {
                        let _ = self.sockets.remove(handle);
                        if slot == 0 {
                            entry.state = SocketState::Closed;
                            break;
                        }
                        entry.spares[slot - 1] = match listen_socket(entry.local_port) {
                            Ok(replacement) => Some(self.sockets.add(replacement)),
                            Err(_) => None,
                        };
                        completed = true;
                        continue;
                    }
                    if state != tcp::State::Established {
                        continue;
                    }
                    let peer = self.sockets.get_mut::<tcp::Socket>(handle).remote_endpoint();
                    let Some(peer) = peer else { continue };
                    let queued = if let Some(free) = entry.pending.iter_mut().find(|slot| slot.is_none()) {
                        *free = Some(PendingAccept { handle, peer });
                        true
                    } else {
                        // The backlog is full: the handshake completed but the
                        // application has not drained the queue. Drop this
                        // connection exactly as an overflowing listen queue
                        // does, and keep the listener available.
                        let _ = self.sockets.remove(handle);
                        false
                    };
                    let replacement = match listen_socket(entry.local_port) {
                        Ok(replacement) => self.sockets.add(replacement),
                        Err(_) => {
                            if slot == 0 {
                                entry.state = SocketState::Closed;
                                break;
                            }
                            entry.spares[slot - 1] = None;
                            continue;
                        }
                    };
                    if slot == 0 {
                        entry.handle = replacement;
                    } else {
                        entry.spares[slot - 1] = Some(replacement);
                    }
                    completed |= queued;
                }
                // Do not return here: other listeners in the same tick may
                // also have connections waiting to be queued.
                accept_ready |= completed;
                continue;
            }
            let state = {
                let socket = self.sockets.get_mut::<tcp::Socket>(entry.handle);
                socket.state()
            };
            match (entry.state, state) {
                (SocketState::Connecting, tcp::State::Established) => {
                    entry.state = SocketState::Connected;
                    entry.error = 0;
                }
                (SocketState::Connecting, tcp::State::Closed) => {
                    entry.state = SocketState::Closed;
                    entry.error = ECONNREFUSED;
                }
                (SocketState::Connecting, tcp::State::SynSent | tcp::State::SynReceived) => {}
                (SocketState::Connected, tcp::State::Closed) => {
                    entry.state = SocketState::Closed;
                    if entry.error == 0 {
                        entry.error = ECONNRESET;
                    }
                }
                _ => {}
            }
        }
        accept_ready
    }

    /// Reports and clears the socket's pending error, the value `SO_ERROR`
    /// returns. A connecting socket has no error until it fails; an established
    /// one has none until its peer resets it.
    fn take_error(&mut self, id: u32) -> Result<i64, i64> {
        let entry = self.entry(id)?;
        let error = entry.error;
        entry.error = 0;
        Ok(error)
    }

    fn slot_of(&self, id: u32) -> Option<usize> {
        let index = (id & 0xff) as usize;
        let generation = id >> 8;
        if index < MAX_SOCKETS && self.generations[index] == generation && self.entries[index].is_some() { Some(index) } else { None }
    }

    fn entry(&mut self, id: u32) -> Result<&mut SocketEntry, i64> {
        let index = self.slot_of(id).ok_or(EBADF)?;
        self.entries[index].as_mut().ok_or(EBADF)
    }

    fn create(&mut self, kind: SocketKind) -> Result<u32, i64> {
        let index = self.entries.iter().position(Option::is_none).ok_or(EMFILE)?;
        let handle = match kind {
            SocketKind::Tcp => self
                .sockets
                .add(tcp::Socket::new(tcp::SocketBuffer::new(vec![0u8; TCP_BUFFER]), tcp::SocketBuffer::new(vec![0u8; TCP_BUFFER]))),
            SocketKind::Udp => self.sockets.add(udp::Socket::new(
                udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; UDP_METADATA], vec![0u8; UDP_PAYLOAD]),
                udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; UDP_METADATA], vec![0u8; UDP_PAYLOAD]),
            )),
            SocketKind::Icmp => self.sockets.add(icmp::Socket::new(
                icmp::PacketBuffer::new(vec![icmp::PacketMetadata::EMPTY; ICMP_METADATA], vec![0u8; ICMP_PAYLOAD]),
                icmp::PacketBuffer::new(vec![icmp::PacketMetadata::EMPTY; ICMP_METADATA], vec![0u8; ICMP_PAYLOAD]),
            )),
        };
        self.generations[index] = stoat_protocol::abi::net::next_socket_generation(self.generations[index]);
        self.entries[index] = Some(SocketEntry {
            kind,
            handle,
            state: SocketState::Open,
            local_port: 0,
            peer: None,
            connected_peer: None,
            rx_timeout_ms: 0,
            tx_timeout_ms: 0,
            error: 0,
            spares: [None; TCP_BACKLOG - 1],
            pending: [None; TCP_BACKLOG],
        });
        Ok((self.generations[index] << 8) | index as u32)
    }

    fn remove(&mut self, id: u32) {
        if let Some(index) = self.slot_of(id)
            && let Some(entry) = self.entries[index].take()
        {
            let _ = self.sockets.remove(entry.handle);
            for handle in entry.spares.into_iter().flatten() {
                let _ = self.sockets.remove(handle);
            }
            for connection in entry.pending.into_iter().flatten() {
                let _ = self.sockets.remove(connection.handle);
            }
        }
    }

    fn bind_port(&mut self, id: u32, address: Option<Ipv4Address>, port: u16) -> Result<(), i64> {
        let local_ip = self.config.ip.map(|cidr| cidr.address());
        if let Some(address) = address
            && !address.is_unspecified()
            && Some(address) != local_ip
        {
            return Err(EADDRNOTAVAIL);
        }
        let (kind, handle, existing, state) = {
            let entry = self.entry(id)?;
            (entry.kind, entry.handle, entry.local_port, entry.state)
        };
        if state != SocketState::Open {
            return Err(EINVAL);
        }
        let port = if port == 0 { self.ephemeral_port() } else { port };
        if existing != 0 && existing != port {
            return Err(EINVAL);
        }
        match kind {
            SocketKind::Tcp => {
                self.entry(id)?.local_port = port;
                Ok(())
            }
            SocketKind::Udp => {
                {
                    let socket = self.sockets.get_mut::<udp::Socket>(handle);
                    socket.bind(IpListenEndpoint { addr: None, port }).map_err(|_| EADDRINUSE)?;
                }
                self.entry(id)?.local_port = port;
                Ok(())
            }
            SocketKind::Icmp => {
                {
                    let socket = self.sockets.get_mut::<icmp::Socket>(handle);
                    socket.bind(icmp::Endpoint::Ident(port)).map_err(|_| EADDRINUSE)?;
                }
                self.entry(id)?.local_port = port;
                Ok(())
            }
        }
    }

    fn connect(&mut self, id: u32, address: Ipv4Address, port: u16) -> Result<bool, i64> {
        let kind = self.entry(id)?.kind;
        match kind {
            SocketKind::Tcp => {
                let (local, handle, state) = {
                    let entry = self.entry(id)?;
                    (entry.local_port, entry.handle, entry.state)
                };
                if state == SocketState::Connected {
                    return Ok(true);
                }
                if state == SocketState::Connecting {
                    return Ok(false);
                }
                if state == SocketState::Closed {
                    return Err(self.entry(id)?.error.max(ECONNRESET));
                }
                if state != SocketState::Open {
                    return Err(EINVAL);
                }
                let local = if local == 0 { self.ephemeral_port() } else { local };
                {
                    let entry = self.entry(id)?;
                    entry.local_port = local;
                    entry.peer = Some(IpEndpoint::new(IpAddress::Ipv4(address), port));
                    entry.state = SocketState::Connecting;
                }
                let result = {
                    let socket = self.sockets.get_mut::<tcp::Socket>(handle);
                    let context = self.iface.context();
                    socket.connect(context, IpEndpoint::new(IpAddress::Ipv4(address), port), IpListenEndpoint { addr: None, port: local })
                };
                if result.is_err() {
                    let entry = self.entry(id)?;
                    entry.state = SocketState::Closed;
                    entry.error = EADDRNOTAVAIL;
                    return Err(EADDRNOTAVAIL);
                }
                let _ = self.tick();
                let state = self.entry(id)?.state;
                Ok(state == SocketState::Connected)
            }
            SocketKind::Udp => {
                let (handle, existing) = {
                    let entry = self.entry(id)?;
                    (entry.handle, entry.local_port)
                };
                let local = if existing == 0 { self.ephemeral_port() } else { existing };
                {
                    let socket = self.sockets.get_mut::<udp::Socket>(handle);
                    if !socket.is_open() {
                        socket.bind(IpListenEndpoint { addr: None, port: local }).map_err(|_| EADDRINUSE)?;
                    }
                }
                let entry = self.entry(id)?;
                entry.local_port = local;
                entry.state = SocketState::Connected;
                entry.connected_peer = Some(IpEndpoint::new(IpAddress::Ipv4(address), port));
                Ok(true)
            }
            SocketKind::Icmp => {
                let entry = self.entry(id)?;
                entry.connected_peer = Some(IpEndpoint::new(IpAddress::Ipv4(address), port));
                entry.state = SocketState::Connected;
                Ok(true)
            }
        }
    }

    fn listen(&mut self, id: u32) -> Result<(), i64> {
        let (kind, handle, port, state) = {
            let entry = self.entry(id)?;
            (entry.kind, entry.handle, entry.local_port, entry.state)
        };
        if kind != SocketKind::Tcp {
            return Err(EOPNOTSUPP);
        }
        if state == SocketState::Listening {
            return Ok(());
        }
        if state != SocketState::Open {
            return Err(EINVAL);
        }
        let port = if port == 0 { self.ephemeral_port() } else { port };
        // Prepare every listener before touching the entry so a partial
        // failure (ENOMEM, port already taken) leaves the old socket in place.
        let mut prepared = Vec::new();
        prepared.try_reserve_exact(TCP_BACKLOG).map_err(|_| ENOMEM)?;
        for _ in 0..TCP_BACKLOG {
            prepared.push(listen_socket(port)?);
        }
        let mut prepared = prepared.into_iter();
        let primary = self.sockets.add(prepared.next().ok_or(ENOMEM)?);
        let mut spares = [None; TCP_BACKLOG - 1];
        for slot in spares.iter_mut() {
            *slot = Some(self.sockets.add(prepared.next().ok_or(ENOMEM)?));
        }
        // The entry's original socket was only a placeholder; it never bound
        // or listened, so it is released here instead of leaking in the set.
        let _ = self.sockets.remove(handle);
        let entry = self.entry(id)?;
        entry.handle = primary;
        entry.spares = spares;
        entry.pending = [None; TCP_BACKLOG];
        entry.local_port = port;
        entry.state = SocketState::Listening;
        Ok(())
    }

    fn accept(&mut self, id: u32) -> Result<Option<u32>, i64> {
        let (kind, local_port, state) = {
            let entry = self.entry(id)?;
            (entry.kind, entry.local_port, entry.state)
        };
        if kind != SocketKind::Tcp {
            return Err(EOPNOTSUPP);
        }
        if state != SocketState::Listening {
            return Err(EINVAL);
        }
        // Refuse before removing a queued connection, so a full descriptor
        // table cannot silently discard an established connection.
        let Some(index) = self.entries.iter().position(Option::is_none) else { return Err(EMFILE) };
        let connection = {
            let entry = self.entry(id)?;
            let mut taken = None;
            for slot in entry.pending.iter_mut() {
                if slot.is_some() {
                    taken = slot.take();
                    break;
                }
            }
            taken
        };
        let Some(connection) = connection else { return Ok(None) };
        self.generations[index] = stoat_protocol::abi::net::next_socket_generation(self.generations[index]);
        let new_id = (self.generations[index] << 8) | index as u32;
        self.entries[index] = Some(SocketEntry {
            kind: SocketKind::Tcp,
            handle: connection.handle,
            state: SocketState::Connected,
            local_port,
            peer: Some(connection.peer),
            connected_peer: Some(connection.peer),
            rx_timeout_ms: 0,
            tx_timeout_ms: 0,
            error: 0,
            spares: [None; TCP_BACKLOG - 1],
            pending: [None; TCP_BACKLOG],
        });
        // One queue slot just freed: poll so the listener can take another.
        let _ = self.tick();
        Ok(Some(new_id))
    }

    fn shutdown(&mut self, id: u32, how: u64) -> Result<(), i64> {
        let (kind, handle) = {
            let entry = self.entry(id)?;
            (entry.kind, entry.handle)
        };
        if kind == SocketKind::Tcp {
            if how == 0 {
                // SHUT_RD: the receive half is closed logically; smoltcp has no
                // half-close from the application side, so data stays buffered.
                return Ok(());
            }
            let socket = self.sockets.get_mut::<tcp::Socket>(handle);
            socket.close();
            let entry = self.entry(id)?;
            if entry.state == SocketState::Connected {
                entry.state = SocketState::Closed;
            }
        }
        Ok(())
    }

    fn tcp_send(&mut self, id: u32, data: &[u8]) -> Result<usize, i64> {
        let (kind, handle, state) = {
            let entry = self.entry(id)?;
            (entry.kind, entry.handle, entry.state)
        };
        if kind != SocketKind::Tcp {
            return Err(EOPNOTSUPP);
        }
        if matches!(state, SocketState::Closed) {
            return Err(EPIPE);
        }
        let (result, must_poll) = {
            let socket = self.sockets.get_mut::<tcp::Socket>(handle);
            if !socket.may_send() {
                (Err(if socket.state() == tcp::State::Established { EAGAIN } else { EPIPE }), false)
            } else {
                match socket.send_slice(data) {
                    Ok(0) => (Err(EAGAIN), false),
                    Ok(count) => (Ok(count), true),
                    Err(_) => (Err(EPIPE), false),
                }
            }
        };
        if must_poll {
            let _ = self.tick();
        }
        result
    }

    fn tcp_recv(&mut self, id: u32, out: &mut [u8]) -> Result<usize, i64> {
        let (kind, handle) = {
            let entry = self.entry(id)?;
            (entry.kind, entry.handle)
        };
        if kind != SocketKind::Tcp {
            return Err(EOPNOTSUPP);
        }
        let (result, may_recv) = {
            let socket = self.sockets.get_mut::<tcp::Socket>(handle);
            let may_recv = socket.may_recv();
            (socket.recv_slice(out), may_recv)
        };
        match result {
            Ok(0) if !may_recv => Ok(0),
            Ok(0) => {
                let _ = self.tick();
                Err(EAGAIN)
            }
            Ok(count) => Ok(count),
            Err(tcp::RecvError::Finished) => Ok(0),
            Err(tcp::RecvError::InvalidState) => {
                // A reset: readable as end of stream after the error is
                // reported once through SO_ERROR.
                let entry = self.entry(id)?;
                if entry.error == 0 {
                    entry.error = ECONNRESET;
                }
                Err(ECONNRESET)
            }
        }
    }

    fn udp_send(&mut self, id: u32, data: &[u8], address: Option<Ipv4Address>, port: Option<u16>) -> Result<usize, i64> {
        let (kind, handle, default_peer, local_port) = {
            let entry = self.entry(id)?;
            (entry.kind, entry.handle, entry.connected_peer, entry.local_port)
        };
        if kind != SocketKind::Udp {
            return Err(EOPNOTSUPP);
        }
        let target = match (address, port) {
            (Some(address), Some(port)) => IpEndpoint::new(IpAddress::Ipv4(address), port),
            _ => default_peer.ok_or(ENOTCONN)?,
        };
        let port = if local_port == 0 { self.ephemeral_port() } else { local_port };
        let (result, must_poll) = {
            let socket = self.sockets.get_mut::<udp::Socket>(handle);
            // POSIX: `sendto` on an unbound datagram socket assigns an
            // ephemeral local port first. smoltcp's `is_open()` is false until
            // `bind`, so an unbound socket used to report ENOTCONN for every
            // datagram — which a portable runtime reads as "not connected".
            if !socket.is_open() && socket.bind(IpListenEndpoint { addr: None, port }).is_err() {
                (Err(EADDRINUSE), false)
            } else {
                match socket.send_slice(data, target) {
                    Ok(()) => (Ok(data.len()), true),
                    Err(udp::SendError::BufferFull) => (Err(EAGAIN), false),
                    Err(udp::SendError::Unaddressable) => (Err(ENETUNREACH), false),
                }
            }
        };
        {
            let entry = self.entry(id)?;
            if entry.local_port == 0 {
                entry.local_port = port;
            }
            if entry.state == SocketState::Open {
                entry.state = SocketState::Connected;
            }
        }
        if must_poll {
            let _ = self.tick();
        }
        result
    }

    fn udp_recv(&mut self, id: u32, out: &mut [u8]) -> Result<(usize, [u8; 4], u16), i64> {
        let (kind, handle) = {
            let entry = self.entry(id)?;
            (entry.kind, entry.handle)
        };
        if kind != SocketKind::Udp {
            return Err(EOPNOTSUPP);
        }
        let result = {
            let socket = self.sockets.get_mut::<udp::Socket>(handle);
            socket.recv_slice(out)
        };
        match result {
            Ok((count, metadata)) => {
                let IpAddress::Ipv4(address) = metadata.endpoint.addr;
                Ok((count, address.octets(), metadata.endpoint.port))
            }
            Err(udp::RecvError::Exhausted) => {
                let _ = self.tick();
                Err(EAGAIN)
            }
            Err(udp::RecvError::Truncated) => Err(EMSGSIZE),
        }
    }

    fn icmp_send(&mut self, id: u32, data: &[u8], address: Option<Ipv4Address>) -> Result<usize, i64> {
        let (kind, handle, peer, existing) = {
            let entry = self.entry(id)?;
            (entry.kind, entry.handle, entry.connected_peer, entry.local_port)
        };
        if kind != SocketKind::Icmp {
            return Err(EOPNOTSUPP);
        }
        let target = match address {
            Some(address) => IpAddress::Ipv4(address),
            None => peer.ok_or(ENOTCONN)?.addr,
        };
        // smoltcp accepts a reply only when its identifier matches the socket's
        // bound endpoint. A raw socket has no bind yet, so choose an identifier,
        // bind it, and rewrite the caller's echo identifier and checksum. This
        // is what a raw ICMP socket is expected to do in-kernel; the application
        // still supplies the type, code and payload.
        let ident = if existing == 0 { self.ephemeral_port() } else { existing };
        if existing == 0 {
            {
                let socket = self.sockets.get_mut::<icmp::Socket>(handle);
                socket.bind(icmp::Endpoint::Ident(ident)).map_err(|_| EADDRINUSE)?;
            }
            self.entry(id)?.local_port = ident;
        }
        let mut packet = data.to_vec();
        if packet.len() >= 8 {
            packet[4] = (ident >> 8) as u8;
            packet[5] = ident as u8;
            packet[2] = 0;
            packet[3] = 0;
            let mut sum = 0u32;
            for pair in packet.chunks(2) {
                let word = if pair.len() == 2 { u16::from(pair[0]) << 8 | u16::from(pair[1]) } else { u16::from(pair[0]) << 8 };
                sum = sum.wrapping_add(u32::from(word));
            }
            while sum >> 16 != 0 {
                sum = (sum & 0xffff) + (sum >> 16);
            }
            let checksum = !(sum as u16);
            packet[2..4].copy_from_slice(&checksum.to_be_bytes());
        }
        let (result, must_poll) = {
            let socket = self.sockets.get_mut::<icmp::Socket>(handle);
            match socket.send_slice(&packet, target) {
                Ok(()) => (Ok(packet.len()), true),
                Err(icmp::SendError::BufferFull) => (Err(EAGAIN), false),
                Err(icmp::SendError::Unaddressable) => (Err(ENETUNREACH), false),
            }
        };
        if must_poll {
            let _ = self.tick();
        }
        result
    }

    fn icmp_recv(&mut self, id: u32, out: &mut [u8]) -> Result<(usize, [u8; 4]), i64> {
        let (kind, handle) = {
            let entry = self.entry(id)?;
            (entry.kind, entry.handle)
        };
        if kind != SocketKind::Icmp {
            return Err(EOPNOTSUPP);
        }
        let result = {
            let socket = self.sockets.get_mut::<icmp::Socket>(handle);
            socket.recv_slice(out)
        };
        match result {
            Ok((count, IpAddress::Ipv4(address))) => Ok((count, address.octets())),
            Err(icmp::RecvError::Exhausted) => {
                let _ = self.tick();
                Err(EAGAIN)
            }
            Err(icmp::RecvError::Truncated) => Err(EMSGSIZE),
        }
    }

    fn ready(&mut self, id: u32, events: i16) -> Result<i16, i64> {
        let (kind, handle, state, has_pending) = {
            let entry = self.entry(id)?;
            (entry.kind, entry.handle, entry.state, entry.pending.iter().any(Option::is_some))
        };
        let mut revents = 0i16;
        match kind {
            SocketKind::Tcp => {
                if state == SocketState::Listening {
                    // A listener becomes readable when a connection is waiting
                    // to be accepted. Reporting POLLIN merely because the
                    // socket is in LISTEN made an idle listener look readable
                    // and sent accept() down the wrong branch.
                    if has_pending {
                        revents |= 1; // POLLIN
                    }
                } else {
                    let socket = self.sockets.get_mut::<tcp::Socket>(handle);
                    if socket.recv_queue() > 0 || !socket.may_recv() {
                        revents |= 1; // POLLIN
                    }
                    if socket.may_send() {
                        revents |= 4; // POLLOUT
                    }
                    if matches!(socket.state(), tcp::State::Closed) {
                        revents |= 16; // POLLHUP
                    }
                }
            }
            SocketKind::Udp => {
                let socket = self.sockets.get_mut::<udp::Socket>(handle);
                if socket.recv_queue() > 0 {
                    revents |= 1;
                }
                if socket.can_send() {
                    revents |= 4;
                }
            }
            SocketKind::Icmp => {
                let socket = self.sockets.get_mut::<icmp::Socket>(handle);
                if socket.recv_queue() > 0 {
                    revents |= 1;
                }
                if socket.can_send() {
                    revents |= 4;
                }
            }
        }
        let revents = revents & (events | 8 | 16);
        Ok(revents)
    }

    fn local(&mut self, id: u32) -> Result<([u8; 4], u16), i64> {
        let ip = self.config.ip.map_or([0; 4], |cidr| cidr.address().octets());
        let (kind, handle, port) = {
            let entry = self.entry(id)?;
            (entry.kind, entry.handle, entry.local_port)
        };
        match kind {
            SocketKind::Tcp => {
                let socket = self.sockets.get_mut::<tcp::Socket>(handle);
                Ok(match socket.local_endpoint() {
                    Some(endpoint) => {
                        let IpAddress::Ipv4(address) = endpoint.addr;
                        (address.octets(), endpoint.port)
                    }
                    None => (ip, port),
                })
            }
            _ => Ok((ip, port)),
        }
    }

    fn peer(&mut self, id: u32) -> Result<([u8; 4], u16), i64> {
        let entry = self.entry(id)?;
        let peer = entry.connected_peer.or(entry.peer).ok_or(ENOTCONN)?;
        let IpAddress::Ipv4(address) = peer.addr;
        Ok((address.octets(), peer.port))
    }

    fn dns_lookup(&mut self, name: &str, now: u64) -> Option<[u8; 4]> {
        let bytes = name.as_bytes();
        for slot in &mut self.dns.cache {
            if let Some(entry) = slot
                && entry.name_len == bytes.len()
                && &entry.name[..entry.name_len] == bytes
            {
                if entry.expires_ms > now {
                    return Some(entry.address);
                }
                *slot = None;
            }
        }
        None
    }

    fn dns_start(&mut self, name: &str, now: u64) -> Result<(), i64> {
        let Some(server) = self.config.dns[0] else { return Err(ENETUNREACH) };
        if name.is_empty() || name.len() > dns::MAX_NAME {
            return Err(EINVAL);
        }
        let random = self.dns.next_random();
        let id = (random >> 32) as u16;
        let mut query = [0u8; dns::MAX_PACKET];
        let length = dns::build_query(id, name, &mut query).ok_or(EINVAL)?;
        let mut socket = udp::Socket::new(
            udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 2], vec![0u8; 1500]),
            udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 2], vec![0u8; 1500]),
        );
        // A random source port in the ephemeral range, retried if another socket owns it. The
        // transaction id and port together are the anti-spoofing nonce; neither may be sequential.
        let mut bound = false;
        for _ in 0..8 {
            let port = 49152 + (self.dns.next_random() as u16 & 0x3fff);
            if socket.bind(IpListenEndpoint { addr: None, port }).is_ok() {
                bound = true;
                break;
            }
        }
        if !bound {
            return Err(EADDRINUSE);
        }
        socket.send_slice(&query[..length], IpEndpoint::new(IpAddress::Ipv4(server), self.config.dns_port)).map_err(|_| ENETUNREACH)?;
        let handle = self.sockets.add(socket);
        let mut stored = [0u8; dns::MAX_NAME + 1];
        stored[..name.len()].copy_from_slice(name.as_bytes());
        self.dns.pending = Some(DnsPending { id, name: stored, name_len: name.len(), handle, started_ms: now, sends: 1 });
        let _ = self.tick();
        Ok(())
    }

    fn dns_tick(&mut self) -> bool {
        let Some(pending) = self.dns.pending.as_ref() else { return false };
        let (handle, id, sent, sends) = (pending.handle, pending.id, pending.started_ms, pending.sends);
        let mut name_buffer = [0u8; dns::MAX_NAME + 1];
        let name_len = pending.name_len;
        name_buffer[..name_len].copy_from_slice(&pending.name[..name_len]);
        let query_name = core::str::from_utf8(&name_buffer[..name_len]).unwrap_or("");
        let now = crate::time::uptime_ms();
        let mut answer = None;
        let mut failure = None;
        let server = self.config.dns[0];
        let server_port = self.config.dns_port;
        {
            let socket = self.sockets.get_mut::<udp::Socket>(handle);
            let mut buffer = [0u8; dns::MAX_PACKET];
            // Drain everything that arrived: strays do not end the wait, so keep reading.
            loop {
                match socket.recv_slice(&mut buffer) {
                    Ok((length, meta)) => {
                        // Only the configured server may answer; a datagram from anywhere else is ignored.
                        let from_server =
                            matches!(meta.endpoint.addr, IpAddress::Ipv4(a) if Some(a) == server) && meta.endpoint.port == server_port;
                        if !from_server {
                            continue;
                        }
                        match dns::classify_for(id, Some(query_name), &buffer[..length]) {
                            dns::Reply::Answer(parsed) => {
                                answer = Some(parsed);
                                break;
                            }
                            dns::Reply::Ignore => {}
                            dns::Reply::Fail(error) => {
                                failure = Some(error);
                                break;
                            }
                        }
                    }
                    Err(udp::RecvError::Truncated) => {
                        failure = Some(dns::DnsError::Malformed);
                        break;
                    }
                    Err(udp::RecvError::Exhausted) => break,
                }
            }
        }
        if answer.is_none() && failure.is_none() {
            match dns::next_step(sends, now.saturating_sub(sent)) {
                dns::Step::Wait => return false,
                dns::Step::Resend => {
                    // The query or its reply was lost (or the server is slow): send the same query again
                    // on the same socket, so a late reply to the first transmission still counts.
                    let mut query = [0u8; dns::MAX_PACKET];
                    let pending = self.dns.pending.as_mut().expect("pending checked above");
                    let name = core::str::from_utf8(&pending.name[..pending.name_len]).unwrap_or("");
                    if let (Some(server), Some(length)) = (server, dns::build_query(id, name, &mut query)) {
                        let socket = self.sockets.get_mut::<udp::Socket>(handle);
                        let _ = socket.send_slice(&query[..length], IpEndpoint::new(IpAddress::Ipv4(server), server_port));
                    }
                    pending.sends += 1;
                    pending.started_ms = now;
                    crate::log::info!("net", "DNS no reply to {}; retrying (attempt {} of {})", name, pending.sends, dns::ATTEMPTS);
                    return true;
                }
                dns::Step::GiveUp => {}
            }
        }
        let pending = self.dns.pending.take().expect("pending checked above");
        let _ = self.sockets.remove(pending.handle);
        if let Some(answer) = answer {
            let ttl = answer.ttl.clamp(5, 300) as u64;
            let index = if let Some(index) = self.dns.cache.iter().position(Option::is_none) {
                index
            } else {
                let mut oldest = 0;
                let mut expiry = u64::MAX;
                for (index, slot) in self.dns.cache.iter().enumerate() {
                    let candidate = slot.as_ref().map_or(0, |entry| entry.expires_ms);
                    if candidate < expiry {
                        expiry = candidate;
                        oldest = index;
                    }
                }
                oldest
            };
            let mut name = [0u8; dns::MAX_NAME + 1];
            name[..pending.name_len].copy_from_slice(&pending.name[..pending.name_len]);
            self.dns.cache[index] =
                Some(DnsCacheEntry { name, name_len: pending.name_len, address: answer.address, expires_ms: now + ttl * 1000 });
            self.dns.last_error = None;
            crate::log::info!(
                "net",
                "DNS {} -> {}.{}.{}.{}",
                String::from_utf8_lossy(&pending.name[..pending.name_len]),
                answer.address[0],
                answer.address[1],
                answer.address[2],
                answer.address[3]
            );
        } else {
            let code = match failure {
                // NXDOMAIN is "no such host", not a refused connection; REFUSED is the refusal; the
                // rest (FORMERR, SERVFAIL, NOTIMP...) are failures of the server.
                Some(dns::DnsError::Server(3)) => ENOENT,
                Some(dns::DnsError::Server(5)) => ECONNREFUSED,
                Some(dns::DnsError::Server(_)) => EIO,
                Some(dns::DnsError::NoAnswer) => ENOENT,
                Some(dns::DnsError::WrongId) | Some(dns::DnsError::WrongName) | Some(dns::DnsError::Malformed) => EIO,
                None => ETIMEDOUT,
            };
            self.dns.last_error = Some((code, now));
            crate::log::warn!("net", "DNS query failed: {}", String::from_utf8_lossy(&pending.name[..pending.name_len]));
        }
        true
    }

    fn resolve(&mut self, name: &str) -> Result<[u8; 4], i64> {
        let now = crate::time::uptime_ms();
        if let Some(address) = self.dns_lookup(name, now) {
            return Ok(address);
        }
        if let Some((code, at)) = self.dns.last_error
            && now.saturating_sub(at) < DNS_ERROR_HOLD_MS
        {
            self.dns.last_error = None;
            return Err(code);
        }
        if self.dns.pending.is_none() {
            self.dns_start(name, now)?;
        } else if let Some(pending) = self.dns.pending.as_ref()
            && (pending.name_len != name.len() || &pending.name[..pending.name_len] != name.as_bytes())
        {
            return Err(EAGAIN);
        }
        let _ = self.tick();
        if let Some(address) = self.dns_lookup(name, crate::time::uptime_ms()) {
            return Ok(address);
        }
        if let Some((code, _)) = self.dns.last_error {
            self.dns.last_error = None;
            return Err(code);
        }
        Err(EAGAIN)
    }
}

fn instant() -> Instant {
    Instant::from_millis(crate::time::uptime_ms() as i64)
}

fn parse_ipv4(text: &str) -> Option<Ipv4Address> {
    let mut octets = [0u8; 4];
    let mut count = 0;
    for part in text.trim().split('.') {
        if count == 4 || part.is_empty() || part.len() > 3 {
            return None;
        }
        octets[count] = part.parse::<u8>().ok()?;
        count += 1;
    }
    (count == 4).then_some(Ipv4Address::new(octets[0], octets[1], octets[2], octets[3]))
}

/// Initialises the NIC and the stack. Called once during boot.
pub fn init() {
    let Some(device) = virtio_net::discover() else {
        crate::log::warn!("net", "no legacy virtio-net device; networking is unavailable");
        return;
    };
    let mac = device.mac();
    let mut network = Network::new(device, mac);
    network.configure();
    let _ = network.tick();
    let initial_state = network.state();
    virtio_net::enable_interrupt(&mut network.device.inner.borrow_mut());
    if NET.set(crate::sync::SpinLock::new("net", Some(network))).is_err() {
        crate::log::error!("net", "network stack initialised twice");
        return;
    }
    crate::log::info!("net", "interface ready (state {})", initial_state.name());
}

/// Polls the NIC and every timer. Safe to call from the desktop task.
pub fn poll() {
    let Some(lock) = NET.get() else { return };
    let changed = {
        let mut guard = lock.lock();
        match guard.as_mut() {
            Some(network) => network.tick(),
            None => false,
        }
    };
    crate::process::wake_net(changed);
}

fn with<R>(f: impl FnOnce(&mut Network) -> R) -> Option<R> {
    let lock = NET.get()?;
    let mut guard = lock.lock();
    guard.as_mut().map(f)
}

fn no_interface() -> i64 {
    ENETDOWN
}

/// Creates a socket and returns its kernel id (not yet a descriptor).
pub fn socket(domain: u64, kind: u64, protocol: u64) -> Result<u32, i64> {
    if domain != u64::from(GOAL_ADDRESS) {
        return Err(EAFNOSUPPORT);
    }
    let kind = match (kind, protocol) {
        (SOCK_STREAM, 0 | 6) => SocketKind::Tcp,
        (SOCK_DGRAM, 0 | 17) => SocketKind::Udp,
        (SOCK_RAW | SOCK_DGRAM, IPPROTO_ICMP) => SocketKind::Icmp,
        (SOCK_STREAM | SOCK_DGRAM | SOCK_RAW, _) => return Err(EPROTONOSUPPORT),
        _ => return Err(EINVAL),
    };
    let _ = (IPPROTO_TCP, IPPROTO_UDP);
    with(|network| network.create(kind)).ok_or_else(no_interface)?
}

/// Releases a socket object; called when its last descriptor is closed.
pub fn close(id: u32) {
    let _ = with(|network| network.remove(id));
}

pub fn bind(id: u32, address: [u8; 4], port: u16) -> Result<(), i64> {
    with(|network| network.bind_port(id, Some(Ipv4Address::new(address[0], address[1], address[2], address[3])), port))
        .ok_or_else(no_interface)?
}

pub fn connect(id: u32, address: [u8; 4], port: u16) -> Result<bool, i64> {
    with(|network| network.connect(id, Ipv4Address::new(address[0], address[1], address[2], address[3]), port)).ok_or_else(no_interface)?
}

pub fn listen(id: u32) -> Result<(), i64> {
    with(|network| network.listen(id)).ok_or_else(no_interface)?
}

pub fn accept(id: u32) -> Result<Option<u32>, i64> {
    with(|network| network.accept(id)).ok_or_else(no_interface)?
}

pub fn send(id: u32, data: &[u8]) -> Result<usize, i64> {
    with(|network| match network.entry(id)?.kind {
        SocketKind::Tcp => network.tcp_send(id, data),
        SocketKind::Udp => network.udp_send(id, data, None, None),
        SocketKind::Icmp => network.icmp_send(id, data, None),
    })
    .ok_or_else(no_interface)?
}

pub fn recv(id: u32, out: &mut [u8]) -> Result<usize, i64> {
    with(|network| {
        let kind = network.entry(id)?.kind;
        match kind {
            SocketKind::Tcp => network.tcp_recv(id, out),
            SocketKind::Udp => network.udp_recv(id, out).map(|(count, _, _)| count),
            SocketKind::Icmp => network.icmp_recv(id, out).map(|(count, _)| count),
        }
    })
    .ok_or_else(no_interface)?
}

pub fn sendto(id: u32, data: &[u8], address: [u8; 4], port: u16) -> Result<usize, i64> {
    with(|network| match network.entry(id)?.kind {
        SocketKind::Tcp => Err(EISCONN),
        SocketKind::Udp => network.udp_send(id, data, Some(Ipv4Address::new(address[0], address[1], address[2], address[3])), Some(port)),
        SocketKind::Icmp => network.icmp_send(id, data, Some(Ipv4Address::new(address[0], address[1], address[2], address[3]))),
    })
    .ok_or_else(no_interface)?
}

pub fn recvfrom(id: u32, out: &mut [u8]) -> Result<(usize, [u8; 4], u16), i64> {
    with(|network| match network.entry(id)?.kind {
        SocketKind::Tcp => Err(EISCONN),
        SocketKind::Udp => network.udp_recv(id, out),
        SocketKind::Icmp => network.icmp_recv(id, out).map(|(count, address)| (count, address, 0)),
    })
    .ok_or_else(no_interface)?
}

pub fn shutdown(id: u32, how: u64) -> Result<(), i64> {
    with(|network| network.shutdown(id, how)).ok_or_else(no_interface)?
}

pub fn local(id: u32) -> Result<([u8; 4], u16), i64> {
    with(|network| network.local(id)).ok_or_else(no_interface)?
}

pub fn peer(id: u32) -> Result<([u8; 4], u16), i64> {
    with(|network| network.peer(id)).ok_or_else(no_interface)?
}

pub fn set_timeout(id: u32, receive_ms: u64, send_ms: u64) -> Result<(), i64> {
    with(|network| {
        let entry = network.entry(id)?;
        entry.rx_timeout_ms = receive_ms;
        entry.tx_timeout_ms = send_ms;
        Ok(())
    })
    .ok_or_else(no_interface)?
}

pub fn timeout(id: u32) -> Result<(u64, u64), i64> {
    with(|network| {
        let entry = network.entry(id)?;
        Ok((entry.rx_timeout_ms, entry.tx_timeout_ms))
    })
    .ok_or_else(no_interface)?
}

pub fn ready(id: u32, events: i16) -> Result<i16, i64> {
    with(|network| network.ready(id, events)).ok_or_else(no_interface)?
}

/// `SO_ERROR`: the socket's pending error, cleared by the read.
pub fn take_error(id: u32) -> Result<i64, i64> {
    with(|network| network.take_error(id)).ok_or_else(no_interface)?
}

pub fn resolve(name: &str) -> Result<[u8; 4], i64> {
    with(|network| network.resolve(name)).ok_or_else(no_interface)?
}

/// The `ip addr`/`ip route` report, also exposed by the NET_INFO system call.
pub fn config_text() -> String {
    let Some(lock) = NET.get() else { return String::from("state=no-interface\n") };
    let guard = lock.lock();
    let Some(network) = guard.as_ref() else { return String::from("state=no-interface\n") };
    let stats = virtio_net::stats();
    let mut text = format!(
        "state={}\nlink={}\nmac={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}\n",
        network.state().name(),
        if network.link_up { "up" } else { "down" },
        network.mac[0],
        network.mac[1],
        network.mac[2],
        network.mac[3],
        network.mac[4],
        network.mac[5]
    );
    match network.config.ip {
        Some(cidr) => {
            text += &format!("ip={}\nprefix={}\n", cidr.address(), cidr.prefix_len());
            text += &format!("netmask={}\n", prefix_mask(cidr.prefix_len()));
        }
        None => text += "ip=none\n",
    }
    let mut gateway = String::from("none");
    if let Some(address) = network.config.gateway {
        gateway = format!("{address}");
        text += &format!("gateway={address}\n");
    }
    if network.config.gateway.is_none() {
        text += "gateway=none\n";
    }
    let _ = gateway;
    for (index, server) in network.config.dns.iter().enumerate() {
        match server {
            Some(address) => text += &format!("dns{index}={address}\n"),
            None => text += &format!("dns{index}=none\n"),
        }
    }
    text += &format!(
        "source={}\nlease_seconds={}\ndhcp={}\nirq={}\n",
        if network.config.static_config {
            "static"
        } else if network.dhcp_lease {
            "dhcp"
        } else {
            "pending"
        },
        network.lease_seconds,
        network.config.dhcp,
        virtio_net::interrupt_mode()
    );
    text += &format!(
        "rx_frames={}\ntx_frames={}\nrx_bytes={}\ntx_bytes={}\nrx_dropped={}\ntx_dropped={}\ninterrupts={}\nerrors={}\nsockets_open={}\n",
        stats.rx_frames,
        stats.tx_frames,
        stats.rx_bytes,
        stats.tx_bytes,
        stats.rx_dropped,
        stats.tx_dropped,
        stats.interrupts,
        stats.errors,
        network.entries.iter().flatten().count()
    );
    text
}

fn prefix_mask(prefix: u8) -> String {
    let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - u32::from(prefix.min(32))) };
    let bytes = mask.to_be_bytes();
    format!("{}.{}.{}.{}", bytes[0], bytes[1], bytes[2], bytes[3])
}
