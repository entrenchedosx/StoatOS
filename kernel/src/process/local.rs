//! Bounded local (AF_UNIX) stream endpoints.
//!
//! Local sockets use the same `tiger_fd::Object::Socket` description as network
//! sockets; their ids set [`LOCAL_FLAG`] so the socket-call layer can route them
//! without a second descriptor type. Every endpoint owns one bounded receive
//! buffer; a send writes into the peer's buffer. Closing or shutting down an
//! endpoint is visible to its peer as EOF, and pending accepted endpoints are
//! released when their listener closes.
//!
//! The table never reuses an id. A closed endpoint keeps its slot so a stale id
//! in a duplicated descriptor cannot alias a newly created socket.

use crate::sync::SpinLock;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use tiger_protocol::abi::{errno::*, net::AF_UNIX};

pub const LOCAL_FLAG: u32 = 0x8000_0000;
const MAX_ENDPOINTS: usize = 64;
const MAX_RX: usize = 64 * 1024;

#[derive(Debug)]
struct Endpoint {
    peer: Option<u32>,
    rx: Vec<u8>,
    head: usize,
    write_closed: bool,
    read_closed: bool,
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

fn slot_for(id: u32) -> Option<usize> {
    if !is_local(id) {
        return None;
    }
    let index = (id & !LOCAL_FLAG) as usize;
    (index < MAX_ENDPOINTS).then_some(index)
}

fn rx_len(endpoint: &Endpoint) -> usize {
    endpoint.rx.len().saturating_sub(endpoint.head)
}

fn find_path(table: &[Endpoint], path: &str) -> Option<u32> {
    table.iter().enumerate().find(|(_, e)| e.active && e.path.as_deref() == Some(path)).map(|(index, _)| LOCAL_FLAG | index as u32)
}

fn new_endpoint(table: &mut Vec<Endpoint>, peer: Option<u32>, path: Option<String>, listening: bool) -> Result<u32, i64> {
    let index = table.len();
    if index >= MAX_ENDPOINTS {
        return Err(ENFILE);
    }
    table.try_reserve(1).map_err(|_| ENOMEM)?;
    let id = LOCAL_FLAG | index as u32;
    table.push(Endpoint {
        peer,
        rx: Vec::new(),
        head: 0,
        write_closed: false,
        read_closed: false,
        listening,
        pending: VecDeque::new(),
        path,
        active: true,
        backlog: 1,
    });
    Ok(id)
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
    new_endpoint(&mut table, None, None, false)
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
    let base = table.len();
    if base + 2 > MAX_ENDPOINTS {
        return Err(ENFILE);
    }
    table.try_reserve(2).map_err(|_| ENOMEM)?;
    let a = LOCAL_FLAG | base as u32;
    let b = LOCAL_FLAG | (base + 1) as u32;
    table.push(Endpoint {
        peer: Some(b),
        rx: Vec::new(),
        head: 0,
        write_closed: false,
        read_closed: false,
        listening: false,
        pending: VecDeque::new(),
        path: None,
        active: true,
        backlog: 1,
    });
    table.push(Endpoint {
        peer: Some(a),
        rx: Vec::new(),
        head: 0,
        write_closed: false,
        read_closed: false,
        listening: false,
        pending: VecDeque::new(),
        path: None,
        active: true,
        backlog: 1,
    });
    Ok((a, b))
}

pub fn bind(id: u32, path: String) -> Result<(), i64> {
    if path.is_empty() || path.len() > 107 {
        return Err(ENAMETOOLONG);
    }
    let mut table = TABLE.lock();
    let index = slot_for(id).ok_or(EBADF)?;
    if !table.get(index).is_some_and(|e| e.active) {
        return Err(EBADF);
    }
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
    let index = slot_for(id).ok_or(EBADF)?;
    let endpoint = table.get_mut(index).filter(|e| e.active).ok_or(EBADF)?;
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
    let client_index = slot_for(id).ok_or(EBADF)?;
    if !table.get(client_index).is_some_and(|e| e.active) {
        return Err(EBADF);
    }
    let listener_id = find_path(&table, &path).ok_or(ECONNREFUSED)?;
    let listener_index = slot_for(listener_id).ok_or(ECONNREFUSED)?;
    if !table[listener_index].listening {
        return Err(ECONNREFUSED);
    }
    if table[listener_index].pending.len() >= table[listener_index].backlog {
        return Err(EAGAIN);
    }
    let base = table.len();
    if base + 2 > MAX_ENDPOINTS {
        return Err(ENFILE);
    }
    table.try_reserve(2).map_err(|_| ENOMEM)?;
    let server = LOCAL_FLAG | base as u32;
    table.push(Endpoint {
        peer: Some(id),
        rx: Vec::new(),
        head: 0,
        write_closed: false,
        read_closed: false,
        listening: false,
        pending: VecDeque::new(),
        path: None,
        active: true,
        backlog: 1,
    });
    table[client_index].peer = Some(server);
    table[listener_index].pending.push_back(server);
    Ok(())
}

pub fn accept(id: u32) -> Result<Option<u32>, i64> {
    let mut table = TABLE.lock();
    let index = slot_for(id).ok_or(EBADF)?;
    loop {
        let candidate = {
            let endpoint = table.get_mut(index).filter(|e| e.active).ok_or(EBADF)?;
            endpoint.pending.pop_front()
        };
        let Some(candidate) = candidate else { return Ok(None) };
        if table.get(slot_for(candidate).ok_or(EBADF)?).is_some_and(|server| server.active) {
            return Ok(Some(candidate));
        }
    }
}

pub fn send(id: u32, data: &[u8]) -> Result<usize, i64> {
    let mut table = TABLE.lock();
    let index = slot_for(id).ok_or(EBADF)?;
    let peer_id = {
        let endpoint = table.get(index).filter(|e| e.active).ok_or(EBADF)?;
        if endpoint.write_closed || endpoint.read_closed {
            return Err(EPIPE);
        }
        endpoint.peer.ok_or(ENOTCONN)?
    };
    let peer_index = slot_for(peer_id).ok_or(EPIPE)?;
    let peer = table.get_mut(peer_index).filter(|e| e.active).ok_or(EPIPE)?;
    if peer.read_closed {
        return Err(EPIPE);
    }
    let space = MAX_RX.saturating_sub(rx_len(peer));
    if space == 0 {
        return Err(EAGAIN);
    }
    let count = data.len().min(space);
    peer.rx.try_reserve(count).map_err(|_| ENOMEM)?;
    peer.rx.extend_from_slice(&data[..count]);
    Ok(count)
}

pub fn recv(id: u32, output: &mut [u8]) -> Result<usize, i64> {
    let mut table = TABLE.lock();
    let index = slot_for(id).ok_or(EBADF)?;
    let (peer_id, available) = {
        let endpoint = table.get_mut(index).filter(|e| e.active).ok_or(EBADF)?;
        if endpoint.read_closed {
            return Ok(0);
        }
        (endpoint.peer, rx_len(endpoint))
    };
    if available == 0 {
        let peer_open = peer_id.and_then(slot_for).and_then(|p| table.get(p)).is_some_and(|p| p.active && !p.write_closed);
        return if peer_open { Err(EAGAIN) } else { Ok(0) };
    }
    let endpoint = table.get_mut(index).filter(|e| e.active).ok_or(EBADF)?;
    let count = output.len().min(available);
    output[..count].copy_from_slice(&endpoint.rx[endpoint.head..endpoint.head + count]);
    endpoint.head += count;
    if endpoint.head > 4096 && endpoint.head * 2 > endpoint.rx.len() {
        endpoint.rx.drain(..endpoint.head);
        endpoint.head = 0;
    }
    Ok(count)
}

pub fn ready(id: u32, events: i16) -> Result<i16, i64> {
    const POLLIN: i16 = 0x001;
    const POLLOUT: i16 = 0x004;
    const POLLHUP: i16 = 0x010;
    const POLLERR: i16 = 0x008;
    let table = TABLE.lock();
    let index = slot_for(id).ok_or(EBADF)?;
    let endpoint = table.get(index).filter(|e| e.active).ok_or(EBADF)?;
    let peer = endpoint.peer.and_then(slot_for).and_then(|p| table.get(p));
    let mut result = 0;
    if rx_len(endpoint) != 0 || endpoint.read_closed || peer.is_none_or(|p| !p.active || p.write_closed) {
        result |= POLLIN;
    }
    if endpoint.active && !endpoint.write_closed && peer.is_some_and(|p| p.active && !p.read_closed) {
        result |= POLLOUT;
    }
    if peer.is_none_or(|p| !p.active) {
        result |= POLLHUP | POLLERR;
    }
    Ok(result & events)
}

pub fn shutdown(id: u32, how: u64) -> Result<(), i64> {
    let mut table = TABLE.lock();
    let index = slot_for(id).ok_or(EBADF)?;
    let endpoint = table.get_mut(index).filter(|e| e.active).ok_or(EBADF)?;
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
    table.get(slot_for(id)?).and_then(|e| e.path.clone())
}

pub fn peer_path(id: u32) -> Option<String> {
    let table = TABLE.lock();
    let endpoint = table.get(slot_for(id)?)?;
    endpoint.peer.and_then(slot_for).and_then(|peer| table.get(peer)).and_then(|peer| peer.path.clone())
}

/// Destroys one endpoint and disconnects its peer. The table lock is held for
/// the whole operation so a concurrent send cannot write into a released slot.
pub fn close(id: u32) {
    let mut table = TABLE.lock();
    let Some(index) = slot_for(id) else { return };
    let (peer, pending) = {
        let Some(endpoint) = table.get_mut(index) else { return };
        if !endpoint.active {
            return;
        }
        endpoint.active = false;
        endpoint.path = None;
        (endpoint.peer.take(), endpoint.pending.drain(..).collect::<Vec<_>>())
    };
    if let Some(peer_index) = peer.and_then(slot_for)
        && let Some(peer_endpoint) = table.get_mut(peer_index)
    {
        peer_endpoint.peer = None;
    }
    for pending in pending {
        if let Some(pending_index) = slot_for(pending)
            && let Some(pending_endpoint) = table.get_mut(pending_index)
        {
            pending_endpoint.active = false;
            pending_endpoint.peer = None;
        }
    }
}
