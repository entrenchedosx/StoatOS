//! Bounded local (AF_UNIX) stream endpoints.
//!
//! Local sockets use the same `stoat_fd::Object::Socket` description as network
//! sockets; their ids set [`LOCAL_FLAG`] so the socket-call layer can route them
//! without a second descriptor type. Every endpoint owns one bounded receive
//! buffer; a send writes into the peer's buffer. Closing or shutting down an
//! endpoint is visible to its peer as EOF, and pending accepted endpoints are
//! released when their listener closes.
//!
//! The table is fixed size and its slots are *reused*, so a long-running system
//! can create and close sockets indefinitely. An id carries the generation of
//! the slot it names: a descriptor duplicated before its endpoint closed holds
//! an id of the old generation, which fails instead of aliasing the endpoint
//! that now occupies the slot.

use crate::sync::SpinLock;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use stoat_fd::DescId;
use stoat_protocol::abi::{errno::*, net::AF_UNIX};

pub const LOCAL_FLAG: u32 = 0x8000_0000;
const MAX_ENDPOINTS: usize = 64;
const MAX_RX: usize = 64 * 1024;
/// Descriptors that may wait in one endpoint's receive queue. A sender blocks
/// with `EAGAIN` beyond this, so a process that never reads cannot make the
/// kernel hold an unbounded number of references.
const MAX_INFLIGHT_RIGHTS: usize = 64;
/// The slot index occupies the low bits of an id; the remaining bits are the
/// generation of that slot's occupancy.
const SLOT_BITS: u32 = 6;
const SLOT_MASK: u32 = (1 << SLOT_BITS) - 1;
const GENERATION_MASK: u32 = 0x7FFF_FFFF >> SLOT_BITS;

/// Descriptors sent with one `sendmsg` and not yet collected by a `recvmsg`.
/// `at` is the stream position of the message's first byte; `empty` marks a
/// message that carried no bytes at all, which is legal for a pure
/// `SCM_RIGHTS` transfer.
#[derive(Clone, Copy, Debug)]
struct PendingRights {
    at: u64,
    empty: bool,
    desc: DescId,
}

#[derive(Debug)]
struct Endpoint {
    /// Generation baked into every id issued for this occupancy of the slot.
    generation: u32,
    peer: Option<u32>,
    rx: Vec<u8>,
    head: usize,
    /// Bytes appended to this endpoint's buffer, ever.
    rx_total: u64,
    /// Bytes the reader has consumed.
    consumed: u64,
    /// Descriptors in flight, with the stream position that delivers them.
    rights: VecDeque<PendingRights>,
    write_closed: bool,
    read_closed: bool,
    /// The peer existed and has gone away. Sending now reports `EPIPE` (and
    /// `SIGPIPE`), while a socket that was never connected reports `ENOTCONN`.
    disconnected: bool,
    listening: bool,
    pending: VecDeque<u32>,
    path: Option<String>,
    active: bool,
    backlog: usize,
}

static TABLE: SpinLock<Vec<Endpoint>> = SpinLock::new("unix-sockets", Vec::new());

pub fn is_local(id: u32) -> bool {
    id & LOCAL_FLAG != 0
}

fn pack(index: usize, generation: u32) -> u32 {
    LOCAL_FLAG | ((generation & GENERATION_MASK) << SLOT_BITS) | index as u32
}

fn slot_for(id: u32) -> Option<usize> {
    if !is_local(id) {
        return None;
    }
    let index = (id & SLOT_MASK) as usize;
    (index < MAX_ENDPOINTS).then_some(index)
}

fn generation_of(id: u32) -> u32 {
    (id & !LOCAL_FLAG) >> SLOT_BITS
}

/// Slot of a live endpoint whose generation matches `id`. A stale id from a
/// previous occupancy of the slot resolves to `None`.
fn lookup(table: &[Endpoint], id: u32) -> Option<usize> {
    let index = slot_for(id)?;
    let endpoint = table.get(index)?;
    (endpoint.active && endpoint.generation == generation_of(id)).then_some(index)
}

fn rx_len(endpoint: &Endpoint) -> usize {
    endpoint.rx.len().saturating_sub(endpoint.head)
}

fn find_path(table: &[Endpoint], path: &str) -> Option<u32> {
    table
        .iter()
        .enumerate()
        .find_map(|(index, endpoint)| (endpoint.active && endpoint.path.as_deref() == Some(path)).then(|| pack(index, endpoint.generation)))
}

fn fresh(generation: u32, peer: Option<u32>, path: Option<String>, listening: bool) -> Endpoint {
    Endpoint {
        generation,
        peer,
        rx: Vec::new(),
        head: 0,
        rx_total: 0,
        consumed: 0,
        rights: VecDeque::new(),
        write_closed: false,
        read_closed: false,
        disconnected: false,
        listening,
        pending: VecDeque::new(),
        path,
        active: true,
        backlog: 1,
    }
}

/// Claims a slot, reusing a closed one. A reused slot starts a new generation,
/// so every id issued for its previous occupant is dead.
fn allocate(table: &mut Vec<Endpoint>, peer: Option<u32>, path: Option<String>, listening: bool) -> Result<u32, i64> {
    if let Some(index) = table.iter().position(|endpoint| !endpoint.active) {
        let next = table[index].generation.wrapping_add(1) & GENERATION_MASK;
        let generation = if next == 0 { 1 } else { next };
        // Replacing the entry drops the closed endpoint's buffers.
        table[index] = fresh(generation, peer, path, listening);
        return Ok(pack(index, generation));
    }
    if table.len() >= MAX_ENDPOINTS {
        return Err(ENFILE);
    }
    table.try_reserve(1).map_err(|_| ENOMEM)?;
    let index = table.len();
    table.push(fresh(1, peer, path, listening));
    Ok(pack(index, 1))
}

/// Creates an unconnected local endpoint for `socket(AF_UNIX, SOCK_STREAM)`.
pub fn socket(domain: u64, kind: u64, protocol: u64) -> Result<u32, i64> {
    if domain != u64::from(AF_UNIX) {
        return Err(EAFNOSUPPORT);
    }
    if kind != 1 || protocol != 0 {
        return Err(EPROTONOSUPPORT);
    }
    let mut table = TABLE.lock();
    allocate(&mut table, None, None, false)
}

/// Creates a connected pair. Both endpoints are active and each owns a
/// descriptor created by the caller; they are peers of each other.
pub fn pair(domain: u64, kind: u64, protocol: u64) -> Result<(u32, u32), i64> {
    if domain != u64::from(AF_UNIX) {
        return Err(EAFNOSUPPORT);
    }
    if kind != 1 || protocol != 0 {
        return Err(EPROTONOSUPPORT);
    }
    let mut table = TABLE.lock();
    let first = allocate(&mut table, None, None, false)?;
    let second = match allocate(&mut table, Some(first), None, false) {
        Ok(id) => id,
        Err(error) => {
            close_locked(&mut table, first);
            return Err(error);
        }
    };
    match lookup(&table, first) {
        Some(index) => table[index].peer = Some(second),
        None => {
            close_locked(&mut table, second);
            return Err(EBADF);
        }
    }
    Ok((first, second))
}

pub fn bind(id: u32, path: String) -> Result<(), i64> {
    if path.is_empty() || path.len() > 107 {
        return Err(ENAMETOOLONG);
    }
    let mut table = TABLE.lock();
    let index = lookup(&table, id).ok_or(EBADF)?;
    if find_path(&table, &path).is_some() {
        return Err(EADDRINUSE);
    }
    table[index].path = Some(path);
    Ok(())
}

pub fn listen(id: u32, backlog: u64) -> Result<(), i64> {
    if backlog > 128 {
        return Err(EINVAL);
    }
    let mut table = TABLE.lock();
    let index = lookup(&table, id).ok_or(EBADF)?;
    let endpoint = &mut table[index];
    if endpoint.path.is_none() {
        return Err(EDESTADDRREQ);
    }
    endpoint.listening = true;
    endpoint.backlog = (backlog as usize).max(1);
    Ok(())
}

/// Connects a new client endpoint to the bound listener at `path`. The accepted
/// endpoint is queued on the listener and only becomes reachable to user code
/// through `accept`.
pub fn connect(id: u32, path: String) -> Result<(), i64> {
    let mut table = TABLE.lock();
    let client_index = lookup(&table, id).ok_or(EBADF)?;
    // A second connect on a connected socket would orphan the first server end:
    // nothing could ever accept or close it.
    if table[client_index].peer.is_some() {
        return Err(EISCONN);
    }
    let listener_id = find_path(&table, &path).ok_or(ECONNREFUSED)?;
    let listener_index = lookup(&table, listener_id).ok_or(ECONNREFUSED)?;
    if !table[listener_index].listening {
        return Err(ECONNREFUSED);
    }
    if table[listener_index].pending.len() >= table[listener_index].backlog {
        return Err(EAGAIN);
    }
    let server = allocate(&mut table, Some(id), None, false)?;
    // `allocate` may have reused a slot, so resolve the indices again rather
    // than trusting the ones found before it ran.
    let (Some(client_index), Some(listener_index)) = (lookup(&table, id), lookup(&table, listener_id)) else {
        close_locked(&mut table, server);
        return Err(EBADF);
    };
    table[client_index].peer = Some(server);
    table[listener_index].pending.push_back(server);
    Ok(())
}

pub fn accept(id: u32) -> Result<Option<u32>, i64> {
    let mut table = TABLE.lock();
    let index = lookup(&table, id).ok_or(EBADF)?;
    loop {
        let Some(candidate) = table[index].pending.pop_front() else { return Ok(None) };
        if lookup(&table, candidate).is_some() {
            return Ok(Some(candidate));
        }
    }
}

/// Appends `data` to the peer's buffer. `all` requires the whole buffer to
/// fit, which a descriptor-carrying message needs: its ancillary data is
/// delivered with the first byte, so a truncated write would attach the
/// descriptors to the wrong message.
fn append(table: &mut [Endpoint], id: u32, data: &[u8], all: bool) -> Result<usize, i64> {
    let index = lookup(table, id).ok_or(EBADF)?;
    let peer_id = match table[index].peer {
        Some(peer) => peer,
        // A shut-down end or a peer that closed is a broken pipe; a socket that
        // never connected is not.
        None if table[index].write_closed || table[index].disconnected => return Err(EPIPE),
        None => return Err(ENOTCONN),
    };
    let peer_index = lookup(table, peer_id).ok_or(EPIPE)?;
    let peer = &mut table[peer_index];
    if peer.read_closed {
        return Err(EPIPE);
    }
    let space = MAX_RX.saturating_sub(rx_len(peer));
    if space == 0 || (all && space < data.len()) {
        return Err(EAGAIN);
    }
    let count = data.len().min(space);
    peer.rx.try_reserve(count).map_err(|_| ENOMEM)?;
    peer.rx.extend_from_slice(&data[..count]);
    peer.rx_total += count as u64;
    Ok(count)
}

pub fn send(id: u32, data: &[u8]) -> Result<usize, i64> {
    let mut table = TABLE.lock();
    append(&mut table, id, data, false)
}

/// Sends `data` with `rights` descriptors attached. The caller has already
/// taken a reference for each descriptor; on failure it must release them.
/// Everything or nothing is sent, so a descriptor is never separated from the
/// bytes that carry it.
pub fn sendmsg(id: u32, data: &[u8], rights: &[DescId]) -> Result<usize, i64> {
    if data.len() > MAX_RX {
        return Err(EMSGSIZE);
    }
    let mut table = TABLE.lock();
    let index = lookup(&table, id).ok_or(EBADF)?;
    // The peer's position is where the message's first byte will land.
    let peer_index = match table[index].peer {
        Some(peer) => lookup(&table, peer).ok_or(EPIPE)?,
        None if table[index].write_closed || table[index].disconnected => return Err(EPIPE),
        None => return Err(ENOTCONN),
    };
    // Both limits are checked before anything is appended, so a refused
    // message never leaves half of itself in the stream.
    if table[peer_index].rights.len() + rights.len() > MAX_INFLIGHT_RIGHTS {
        return Err(EAGAIN);
    }
    table[peer_index].rights.try_reserve(rights.len()).map_err(|_| ENOMEM)?;
    let at = table[peer_index].rx_total;
    let empty = data.is_empty();
    let count = append(&mut table, id, data, true)?;
    if !rights.is_empty() {
        for &desc in rights {
            table[peer_index].rights.push_back(PendingRights { at, empty, desc });
        }
    }
    Ok(count)
}

/// Receives data without a control buffer. Descriptors that travelled with the
/// bytes are still taken off the queue and returned: the reader cannot receive
/// them, so the caller must release them (POSIX closes them), otherwise a plain
/// `read` would leave them queued and every later read would report end of file.
pub fn recv(id: u32, output: &mut [u8]) -> Result<(usize, Vec<DescId>), i64> {
    recvmsg(id, output)
}

/// Receives data and every attached descriptor that became deliverable. Returns
/// the byte count and the descriptors, each with a reference the caller now
/// owns; the caller installs what fits and releases the rest.
pub fn recvmsg(id: u32, output: &mut [u8]) -> Result<(usize, Vec<DescId>), i64> {
    let mut table = TABLE.lock();
    let index = lookup(&table, id).ok_or(EBADF)?;
    let (peer_id, available, deliverable) = {
        let endpoint = &table[index];
        if endpoint.read_closed {
            return Ok((0, Vec::new()));
        }
        let deliverable = endpoint.rights.iter().filter(|rights| delivery_due(rights, endpoint.consumed)).count();
        (endpoint.peer, rx_len(endpoint), deliverable)
    };
    if available == 0 && deliverable == 0 {
        let peer_open = peer_id.and_then(|peer| lookup(&table, peer)).is_some_and(|peer| !table[peer].write_closed);
        return if peer_open { Err(EAGAIN) } else { Ok((0, Vec::new())) };
    }
    // Everything that can fail happens before the endpoint changes: once bytes
    // and descriptors are taken off the queue they have to reach the caller.
    let mut rights = Vec::new();
    rights.try_reserve_exact(table[index].rights.len()).map_err(|_| ENOMEM)?;
    let endpoint = &mut table[index];
    let count = output.len().min(available);
    output[..count].copy_from_slice(&endpoint.rx[endpoint.head..endpoint.head + count]);
    endpoint.head += count;
    endpoint.consumed += count as u64;
    if endpoint.head > 4096 && endpoint.head * 2 > endpoint.rx.len() {
        endpoint.rx.drain(..endpoint.head);
        endpoint.head = 0;
    }
    while let Some(front) = endpoint.rights.front() {
        if !delivery_due(front, endpoint.consumed) {
            break;
        }
        let front = endpoint.rights.pop_front().expect("checked above");
        rights.push(front.desc);
    }
    Ok((count, rights))
}

/// Every endpoint that holds descriptors in flight, with those descriptors.
/// The collector in the scheduler uses it to find reference cycles.
pub fn inflight() -> Vec<(u32, Vec<DescId>)> {
    let table = TABLE.lock();
    let mut out = Vec::new();
    for (index, endpoint) in table.iter().enumerate() {
        if !endpoint.active || endpoint.rights.is_empty() {
            continue;
        }
        let mut descs = Vec::new();
        if descs.try_reserve_exact(endpoint.rights.len()).is_err() || out.try_reserve(1).is_err() {
            return Vec::new();
        }
        descs.extend(endpoint.rights.iter().map(|rights| rights.desc));
        out.push((pack(index, endpoint.generation), descs));
    }
    out
}

/// Removes and returns every descriptor in flight to endpoint `id`; the caller
/// owns their references.
pub fn drain_rights(id: u32) -> Vec<DescId> {
    let mut table = TABLE.lock();
    match lookup(&table, id) {
        Some(index) => table[index].rights.drain(..).map(|rights| rights.desc).collect(),
        None => Vec::new(),
    }
}

/// A message's descriptors become visible once the reader has consumed its
/// first byte (or immediately, for a message that carried no bytes).
fn delivery_due(rights: &PendingRights, consumed: u64) -> bool {
    if rights.empty { consumed >= rights.at } else { consumed > rights.at }
}

pub fn ready(id: u32, events: i16) -> Result<i16, i64> {
    const POLLIN: i16 = 0x001;
    const POLLOUT: i16 = 0x004;
    const POLLHUP: i16 = 0x010;
    const POLLERR: i16 = 0x008;
    let table = TABLE.lock();
    let index = lookup(&table, id).ok_or(EBADF)?;
    let endpoint = &table[index];
    let mut result = 0;
    if endpoint.listening {
        // A listener is readable when a connection is queued. It is not
        // writable and a missing peer is not a hangup.
        if !endpoint.pending.is_empty() {
            result |= POLLIN;
        }
        return Ok(result & events);
    }
    let peer = endpoint.peer.and_then(|peer| lookup(&table, peer)).map(|peer| &table[peer]);
    let rights_waiting = endpoint.rights.front().is_some_and(|rights| delivery_due(rights, endpoint.consumed));
    if rx_len(endpoint) != 0 || rights_waiting || endpoint.read_closed || peer.is_none_or(|peer| peer.write_closed) {
        result |= POLLIN;
    }
    if !endpoint.write_closed && peer.is_some_and(|peer| !peer.read_closed) {
        result |= POLLOUT;
    }
    if peer.is_none() {
        result |= POLLHUP | POLLERR;
    }
    Ok(result & events)
}

pub fn shutdown(id: u32, how: u64) -> Result<(), i64> {
    let mut table = TABLE.lock();
    let index = lookup(&table, id).ok_or(EBADF)?;
    let endpoint = &mut table[index];
    match how {
        0 => endpoint.read_closed = true,
        1 => endpoint.write_closed = true,
        2 => {
            endpoint.read_closed = true;
            endpoint.write_closed = true;
        }
        _ => return Err(EINVAL),
    }
    Ok(())
}

pub fn path(id: u32) -> Option<String> {
    let table = TABLE.lock();
    table.get(lookup(&table, id)?).and_then(|endpoint| endpoint.path.clone())
}

pub fn peer_path(id: u32) -> Option<String> {
    let table = TABLE.lock();
    let endpoint = table.get(lookup(&table, id)?)?;
    let peer = endpoint.peer?;
    table.get(lookup(&table, peer)?).and_then(|peer| peer.path.clone())
}

/// Destroys one endpoint, releases its buffers and disconnects its peer. The
/// table lock is held for the whole operation so a concurrent send cannot write
/// into a released slot. Descriptors that were in flight to a reader that will
/// never run are returned: the caller still owns their references and must
/// release them.
pub fn close(id: u32) -> Vec<DescId> {
    let mut table = TABLE.lock();
    close_locked(&mut table, id)
}

fn close_locked(table: &mut Vec<Endpoint>, id: u32) -> Vec<DescId> {
    let Some(index) = lookup(table, id) else { return Vec::new() };
    let (peer, pending, mut released) = {
        let endpoint = &mut table[index];
        let peer = endpoint.peer.take();
        let pending: Vec<u32> = endpoint.pending.drain(..).collect();
        endpoint.active = false;
        endpoint.path = None;
        endpoint.read_closed = true;
        endpoint.write_closed = true;
        endpoint.listening = false;
        // Give the receive buffer back now: a closed endpoint must not retain
        // up to `MAX_RX` of kernel heap until the machine reboots.
        endpoint.rx = Vec::new();
        endpoint.head = 0;
        let released: Vec<DescId> = endpoint.rights.drain(..).map(|rights| rights.desc).collect();
        (peer, pending, released)
    };
    if let Some(peer_index) = peer.and_then(|peer| lookup(table, peer)) {
        table[peer_index].peer = None;
        table[peer_index].disconnected = true;
    }
    // A pending connection whose listener goes away is closed too, which tells
    // the connecting client that nobody will ever accept it.
    for pending in pending {
        released.extend(close_locked(table, pending));
    }
    released
}

/// Boot-time self-test for the endpoint table. Runs before any userspace
/// exists, so it can use the table directly and must leave it empty.
///
/// The kernel binary has no host test harness (`test = false`), so this is the
/// regression check that the smoke test actually executes.
pub fn selftest() {
    *TABLE.lock() = Vec::new();

    // The defect this test was written for: a boot used to be limited to 64
    // lifetime endpoint creations because closed slots were never reclaimed.
    for cycle in 0..(MAX_ENDPOINTS * 4) {
        let id = socket(u64::from(AF_UNIX), 1, 0).unwrap_or_else(|_| panic!("unix socket cycle {cycle} failed: slots are not reused"));
        close(id);
    }
    assert_eq!(TABLE.lock().len(), 1, "create/close cycles must reuse one slot, not grow the table");

    // A stale id must never reach the endpoint that reused its slot.
    let stale = socket(u64::from(AF_UNIX), 1, 0).expect("unix socket");
    close(stale);
    let fresh = socket(u64::from(AF_UNIX), 1, 0).expect("unix socket");
    assert_eq!(slot_for(stale), slot_for(fresh), "the slot is reused");
    assert_ne!(stale, fresh, "a reused slot must issue a new generation");
    assert_eq!(send(stale, b"x"), Err(EBADF), "stale id reached a live endpoint");
    assert_eq!(recv(stale, &mut [0u8; 4]), Err(EBADF), "stale id reached a live endpoint");
    assert_eq!(shutdown(stale, 1), Err(EBADF), "stale id reached a live endpoint");
    assert!(ready(stale, 0x7fff).is_err(), "stale id is pollable");
    close(fresh);

    // The whole table fills, a refused creation leaks nothing, and one close
    // makes room again.
    let mut ids = Vec::new();
    for _ in 0..MAX_ENDPOINTS {
        ids.push(socket(u64::from(AF_UNIX), 1, 0).expect("unix socket"));
    }
    assert_eq!(socket(u64::from(AF_UNIX), 1, 0), Err(ENFILE), "a full table must report ENFILE");
    close(ids[7]);
    let released = ids[7];
    let reused = socket(u64::from(AF_UNIX), 1, 0).expect("the freed slot is reused");
    assert_eq!(slot_for(reused), Some(7));
    for id in ids.into_iter().filter(|&id| id != released) {
        close(id);
    }
    close(reused);

    // A closed endpoint returns its receive buffer instead of retaining up to
    // 64 KiB of kernel heap for the rest of the boot.
    let (a, b) = pair(u64::from(AF_UNIX), 1, 0).expect("socketpair");
    assert_eq!(send(a, &[7u8; 4096]), Ok(4096));
    assert_eq!(recv(b, &mut [0u8; 16]).map(|(count, _)| count), Ok(16));
    assert!(TABLE.lock()[slot_for(b).expect("slot")].rx.capacity() >= 4096);
    close(b);
    assert_eq!(TABLE.lock()[slot_for(b).expect("slot")].rx.capacity(), 0, "buffered bytes were not released");
    close(a);

    // Data order and EOF.
    let (a, b) = pair(u64::from(AF_UNIX), 1, 0).expect("socketpair");
    assert_eq!(send(a, b"hello"), Ok(5));
    let mut out = [0u8; 8];
    assert_eq!(recv(b, &mut out[..2]).map(|(count, _)| count), Ok(2));
    assert_eq!(&out[..2], b"he");
    assert_eq!(recv(b, &mut out).map(|(count, _)| count), Ok(3));
    assert_eq!(&out[..3], b"llo");
    assert_eq!(recv(b, &mut out), Err(EAGAIN), "an open peer with no data blocks");
    close(a);
    assert_eq!(recv(b, &mut out).map(|(count, _)| count), Ok(0), "peer close is EOF");
    close(b);

    // A listener is readable only while a connection is queued, and a second
    // connect fails instead of orphaning the first server end.
    let listener = socket(u64::from(AF_UNIX), 1, 0).expect("listener");
    bind(listener, String::from("/tmp/stoat-selftest.sock")).expect("bind");
    assert_eq!(bind(listener, String::from("/tmp/stoat-selftest.sock")), Err(EADDRINUSE));
    listen(listener, 4).expect("listen");
    assert_eq!(ready(listener, 0x001), Ok(0), "an idle listener is not readable");
    let client = socket(u64::from(AF_UNIX), 1, 0).expect("client");
    connect(client, String::from("/tmp/stoat-selftest.sock")).expect("connect");
    assert_eq!(connect(client, String::from("/tmp/stoat-selftest.sock")), Err(EISCONN));
    assert_eq!(ready(listener, 0x001), Ok(0x001), "a queued connection must poll readable");
    let server = accept(listener).expect("accept").expect("a connection is queued");
    assert_eq!(ready(listener, 0x001), Ok(0), "accept drains the queue");
    // An accepted connection is independent of its listener, as in POSIX.
    assert_eq!(send(client, b"hi"), Ok(2));
    assert_eq!(recv(server, &mut out[..2]).map(|(count, _)| count), Ok(2));
    assert_eq!(&out[..2], b"hi");
    close(listener);
    assert_eq!(send(client, b"still"), Ok(5), "an accepted connection survives its listener");
    close(server);
    close(client);

    // Closing a listener *before* accept closes the queued connection, which
    // wakes the connecting client with EOF instead of leaving it blocked.
    let listener = socket(u64::from(AF_UNIX), 1, 0).expect("listener");
    bind(listener, String::from("/tmp/stoat-pending.sock")).expect("bind");
    listen(listener, 4).expect("listen");
    let client = socket(u64::from(AF_UNIX), 1, 0).expect("client");
    connect(client, String::from("/tmp/stoat-pending.sock")).expect("connect");
    close(listener);
    assert_eq!(recv(client, &mut out).map(|(count, _)| count), Ok(0), "closing the listener must close the pending connection");
    close(client);

    // A peer that goes away wakes a reader with EOF and reports hangup.
    let (a, b) = pair(u64::from(AF_UNIX), 1, 0).expect("socketpair");
    close(a);
    assert_eq!(recv(b, &mut out).map(|(count, _)| count), Ok(0));
    assert_ne!(ready(b, 0x010).expect("poll"), 0, "a vanished peer is POLLHUP");
    close(b);

    assert!(TABLE.lock().iter().all(|endpoint| !endpoint.active), "unix socket self-test leaked an endpoint");
    crate::log::info!("selftest", "unix sockets: ok (slot reuse, stale ids, EOF, poll, listener teardown)");
}
