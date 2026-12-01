//! BSD socket system calls (ABI 1.2, calls 73-88).
//!
//! A descriptor carries an `Object::Socket` description; the kernel socket id
//! behind it is never accepted from userspace directly. Every address and
//! buffer is validated before it is read or written, and a call that cannot
//! progress marks its task `NetWait` and is restarted, so a blocking socket
//! never runs a kernel continuation or holds a lock while waiting.

use alloc::string::String;
use alloc::vec::Vec;

use super::local;
use super::posix::Flow;
use super::{Scheduler, State, user_bytes, user_output};
use crate::time;
use stoat_fd::Object;
use stoat_protocol::abi::{
    errno::*,
    net::{
        self as netabi, AF_INET, AF_UNIX, MAX_POLL_FDS, POLLHUP, POLLIN, POLLOUT, RECVFROM2_ADDRESS_BYTES, SHUT_RDWR, SHUT_WR, SO_ERROR,
        SO_RCVTIMEO, SO_REUSEADDR, SO_SNDTIMEO, SOCKADDR_IN_BYTES, SOL_SOCKET,
    },
    open::{O_NONBLOCK, O_RDWR},
    syscall as sys,
};

const MAX_IO: usize = 64 * 1024;
/// A blocking connect gives up after this long even without SO_RCVTIMEO.
const CONNECT_TIMEOUT_MS: u64 = 30_000;
const RESOLVE_TIMEOUT_MS: u64 = 5_000;

/// The behaviour flags of one call: the description's `O_NONBLOCK` combined with
/// the per-call `MSG_DONTWAIT` and `MSG_NOSIGNAL` the caller passed. Description
/// flags never carry `MSG_NOSIGNAL` (it is outside the open-flag set), so the two
/// vocabularies cannot collide. Unknown bits are refused instead of ignored.
fn call_flags(description: u32, requested: u64) -> Result<u32, i64> {
    if requested & !u64::from(netabi::MSG_NOSIGNAL | netabi::MSG_DONTWAIT) != 0 {
        return Err(EOPNOTSUPP);
    }
    let mut flags = description & O_NONBLOCK;
    if requested & u64::from(netabi::MSG_DONTWAIT) != 0 {
        flags |= O_NONBLOCK;
    }
    if requested & u64::from(netabi::MSG_NOSIGNAL) != 0 {
        flags |= netabi::MSG_NOSIGNAL;
    }
    Ok(flags)
}

fn socket_id(s: &Scheduler, leader: usize, fd: u64) -> Result<(u32, u32), i64> {
    let entry = s.tasks[leader].fds.as_deref().ok_or(EBADF)?.get(fd)?;
    let description = s.files.get(entry.desc).ok_or(EBADF)?;
    match description.object {
        Object::Socket { id } => Ok((id, description.flags)),
        _ => Err(ENOTSOCK),
    }
}

fn open_socket(s: &mut Scheduler, leader: usize, id: u32) -> Result<i64, i64> {
    let Scheduler { files, tasks, .. } = s;
    let table = tasks[leader].fds.as_deref_mut().ok_or(EBADF)?;
    let result = stoat_fd::open(files, table, Object::Socket { id }, O_RDWR, false);
    match result {
        Ok(fd) => Ok(fd as i64),
        Err(error) => {
            if local::is_local(id) {
                s.release_local(id);
            } else {
                crate::net::close(id);
            }
            Err(error)
        }
    }
}

fn read_address(s: &Scheduler, address: u64, length: u64) -> Result<([u8; 4], u16), i64> {
    if length < SOCKADDR_IN_BYTES as u64 {
        return Err(EINVAL);
    }
    let bytes = user_bytes(s, address, SOCKADDR_IN_BYTES as u64)?;
    let family = u16::from_le_bytes([bytes[0], bytes[1]]);
    if family != AF_INET {
        return Err(EAFNOSUPPORT);
    }
    let port = u16::from_be_bytes([bytes[2], bytes[3]]);
    let mut ip = [0u8; 4];
    ip.copy_from_slice(&bytes[4..8]);
    Ok((ip, port))
}

fn write_address(s: &Scheduler, address: u64, length_ptr: u64, ip: [u8; 4], port: u16) -> Result<(), i64> {
    let mut bytes = [0u8; SOCKADDR_IN_BYTES];
    bytes[0..2].copy_from_slice(&AF_INET.to_le_bytes());
    bytes[2..4].copy_from_slice(&port.to_be_bytes());
    bytes[4..8].copy_from_slice(&ip);
    // `accept`, `getsockname`, `getpeername` and `recvfrom` all report a
    // `sockaddr_in`. The value-result pointer carries the caller's capacity;
    // writing all 16 bytes regardless would overrun a smaller caller buffer.
    let capacity = if length_ptr != 0 {
        let raw = user_bytes(s, length_ptr, 4)?;
        u32::from_le_bytes(raw.as_slice().try_into().expect("four bytes")) as usize
    } else {
        SOCKADDR_IN_BYTES
    };
    if address != 0 {
        if capacity < 2 {
            return Err(EINVAL);
        }
        let count = SOCKADDR_IN_BYTES.min(capacity);
        user_output(s, address, count as u64, &bytes[..count])?;
    }
    if length_ptr != 0 {
        // POSIX reports the full address length even when the buffer was too
        // small and only a truncated copy was written.
        user_output(s, length_ptr, 4, &(SOCKADDR_IN_BYTES as u32).to_le_bytes())?;
    }
    Ok(())
}

const SOCKADDR_UN_BYTES: usize = 110;

fn read_unix_address(s: &Scheduler, address: u64, length: u64) -> Result<String, i64> {
    if !(2..=SOCKADDR_UN_BYTES as u64).contains(&length) {
        return Err(EINVAL);
    }
    let bytes = user_bytes(s, address, length)?;
    if u16::from_le_bytes([bytes[0], bytes[1]]) != AF_UNIX {
        return Err(EAFNOSUPPORT);
    }
    let end = bytes[2..].iter().position(|&byte| byte == 0).map_or(bytes.len(), |n| n + 2);
    if end <= 2 {
        return Err(EINVAL);
    }
    let path = core::str::from_utf8(&bytes[2..end]).map_err(|_| EINVAL)?;
    if path.len() > 107 {
        return Err(ENAMETOOLONG);
    }
    Ok(path.into())
}

fn write_unix_address(s: &Scheduler, address: u64, length_ptr: u64, path: Option<&str>) -> Result<(), i64> {
    let path = path.unwrap_or("");
    let length = 2 + path.len() + 1;
    let mut bytes = [0u8; SOCKADDR_UN_BYTES];
    bytes[0..2].copy_from_slice(&AF_UNIX.to_le_bytes());
    bytes[2..2 + path.len()].copy_from_slice(path.as_bytes());
    if address != 0 {
        let capacity = if length_ptr != 0 {
            let raw = user_bytes(s, length_ptr, 4)?;
            u32::from_le_bytes(raw.as_slice().try_into().expect("four bytes")) as usize
        } else {
            SOCKADDR_UN_BYTES
        };
        if capacity < 2 {
            return Err(EINVAL);
        }
        let count = length.min(capacity);
        user_output(s, address, count as u64, &bytes[..count])?;
        if length_ptr != 0 {
            user_output(s, length_ptr, 4, &(count as u32).to_le_bytes())?;
        }
    } else if length_ptr != 0 {
        user_output(s, length_ptr, 4, &(length as u32).to_le_bytes())?;
    }
    Ok(())
}

fn close_fd(s: &mut Scheduler, leader: usize, fd: i64) {
    let Scheduler { files, tasks, .. } = s;
    if let Some(table) = tasks[leader].fds.as_deref_mut() {
        let _ = stoat_fd::close(files, table, fd as u64);
    }
}

/// Sleeps the caller until a socket changes or its timeout expires.
fn wait(s: &mut Scheduler, i: usize, flow: &mut Flow, timeout_ms: u64) -> Result<i64, i64> {
    let now = time::uptime_ms();
    let deadline = if s.tasks[i].net_deadline == 0 {
        if timeout_ms == 0 { u64::MAX } else { now.saturating_add(timeout_ms) }
    } else {
        s.tasks[i].net_deadline
    };
    if deadline != u64::MAX && now >= deadline {
        s.tasks[i].net_deadline = 0;
        return Err(ETIMEDOUT);
    }
    s.tasks[i].net_deadline = deadline;
    s.tasks[i].state = State::NetWait;
    flow.restart = true;
    Ok(0)
}

fn finish(s: &mut Scheduler, i: usize, result: Result<i64, i64>) -> Result<i64, i64> {
    s.tasks[i].net_deadline = 0;
    result
}

fn io_timeouts(id: u32) -> (u64, u64) {
    crate::net::timeout(id).unwrap_or((0, 0))
}

/// Ambient network authority for the calling process. Every entry point that
/// can reach the network without a descriptor a broker explicitly handed over
/// goes through this predicate, so the restricted default stays default-deny.
fn network_permitted(s: &Scheduler, leader: usize) -> bool {
    s.tasks[leader].sandbox.as_ref().is_none_or(|policy| policy.permits_network())
}

pub(super) fn call(s: &mut Scheduler, i: usize, leader: usize, number: u64, a: [u64; 4], flow: &mut Flow) -> Result<i64, i64> {
    match number {
        sys::SOCKET => {
            // A restricted content process has no ambient network authority.
            // AF_UNIX remains available for local IPC and for descriptors a
            // broker explicitly passes with SCM_RIGHTS; raw AF_INET sockets
            // must be granted as a descriptor, not created by the renderer.
            if a[0] != u64::from(AF_UNIX) && !network_permitted(s, leader) {
                return Err(EACCES);
            }
            let id = if a[0] == u64::from(AF_UNIX) { local::socket(a[0], a[1], a[2])? } else { crate::net::socket(a[0], a[1], a[2])? };
            open_socket(s, leader, id)
        }
        sys::SOCKETPAIR => {
            if a[0] != u64::from(AF_UNIX) || a[1] != 1 || a[2] != 0 {
                return Err(EOPNOTSUPP);
            }
            let (first_id, second_id) = local::pair(a[0], a[1], a[2])?;
            let first = match open_socket(s, leader, first_id) {
                Ok(fd) => fd,
                Err(error) => {
                    // `open_socket` closes the endpoint it could not install,
                    // so only the other end is left to release here.
                    s.release_local(second_id);
                    return Err(error);
                }
            };
            let second = match open_socket(s, leader, second_id) {
                Ok(fd) => fd,
                Err(error) => {
                    close_fd(s, leader, first);
                    s.release_sockets();
                    return Err(error);
                }
            };
            let mut pair = [0u8; 8];
            pair[..4].copy_from_slice(&(first as i32).to_le_bytes());
            pair[4..].copy_from_slice(&(second as i32).to_le_bytes());
            if user_output(s, a[3], 8, &pair).is_err() {
                close_fd(s, leader, first);
                close_fd(s, leader, second);
                s.release_sockets();
                return Err(EFAULT);
            }
            finish(s, i, Ok(0))
        }
        sys::BIND => {
            let (id, _) = socket_id(s, leader, a[0])?;
            if local::is_local(id) {
                let path = read_unix_address(s, a[1], a[2])?;
                // A restricted process may claim a service name only inside its
                // own tree; binding elsewhere would let it impersonate a broker
                // endpoint for a trusted client.
                let path = super::sandbox_socket_path(s, leader, &path, true)?;
                local::bind(id, path)?;
                return Ok(0);
            }
            let (ip, port) = read_address(s, a[1], a[2])?;
            crate::net::bind(id, ip, port)?;
            Ok(0)
        }
        sys::CONNECT => {
            let (id, flags) = socket_id(s, leader, a[0])?;
            if local::is_local(id) {
                let path = read_unix_address(s, a[1], a[2])?;
                // Reaching a service by name is subject to the same policy as
                // reading it: an authorised handle is the way across.
                let path = super::sandbox_socket_path(s, leader, &path, false)?;
                local::connect(id, path)?;
                s.wake_socket_waiters();
                return finish(s, i, Ok(0));
            }
            let (ip, port) = read_address(s, a[1], a[2])?;
            match crate::net::connect(id, ip, port) {
                Ok(true) => finish(s, i, Ok(0)),
                Ok(false) if flags & O_NONBLOCK != 0 => finish(s, i, Err(EINPROGRESS)),
                Ok(false) => {
                    let (rx, _) = io_timeouts(id);
                    let timeout = if rx == 0 { CONNECT_TIMEOUT_MS } else { rx };
                    wait(s, i, flow, timeout)
                }
                Err(code) => finish(s, i, Err(code)),
            }
        }
        sys::LISTEN => {
            let (id, _) = socket_id(s, leader, a[0])?;
            if a[1] > 128 {
                return Err(EINVAL);
            }
            if local::is_local(id) {
                local::listen(id, a[1])?;
            } else {
                crate::net::listen(id)?;
            }
            Ok(0)
        }
        sys::ACCEPT => {
            let (id, flags) = socket_id(s, leader, a[0])?;
            if local::is_local(id) {
                match local::accept(id)? {
                    Some(new_id) => {
                        // `open_socket` closes the endpoint itself when it cannot
                        // install a descriptor, so every failure after this point
                        // must release the descriptor as well as the endpoint.
                        // `open_socket` already tore the endpoint down when it
                        // could not install a descriptor.
                        let fd = open_socket(s, leader, new_id)?;
                        let path = local::path(new_id);
                        if let Err(error) = write_unix_address(s, a[1], a[2], path.as_deref()) {
                            close_fd(s, leader, fd);
                            s.release_sockets();
                            return Err(error);
                        }
                        s.wake_socket_waiters();
                        return finish(s, i, Ok(fd));
                    }
                    None if flags & O_NONBLOCK != 0 => return finish(s, i, Err(EAGAIN)),
                    None => return wait(s, i, flow, u64::MAX),
                }
            }
            match crate::net::accept(id)? {
                Some(new_id) => {
                    let fd = open_socket(s, leader, new_id)?;
                    if let Ok((ip, port)) = crate::net::peer(new_id)
                        && let Err(error) = write_address(s, a[1], a[2], ip, port)
                    {
                        // The descriptor was never returned to the caller, so a
                        // failed address copy must not leave it (or the accepted
                        // socket behind it) allocated.
                        close_fd(s, leader, fd);
                        s.release_sockets();
                        return Err(error);
                    }
                    finish(s, i, Ok(fd))
                }
                None if flags & O_NONBLOCK != 0 => finish(s, i, Err(EAGAIN)),
                None => {
                    let (rx, _) = io_timeouts(id);
                    wait(s, i, flow, if rx == 0 { u64::MAX } else { rx })
                }
            }
        }
        sys::SEND => {
            let (id, flags) = socket_id(s, leader, a[0])?;
            let flags = call_flags(flags, a[3])?;
            let length = a[2].min(MAX_IO as u64) as usize;
            let bytes = user_bytes(s, a[1], length as u64)?;
            send_bytes(s, i, leader, flow, id, &bytes, flags)
        }
        sys::RECV => {
            let (id, flags) = socket_id(s, leader, a[0])?;
            let flags = call_flags(flags, a[3])?;
            let length = a[2].min(MAX_IO as u64) as usize;
            recv_into(s, i, leader, flow, id, a[1], length, flags)
        }
        sys::SENDTO => {
            let (id, flags) = socket_id(s, leader, a[0])?;
            // sendto(fd, buffer, length, sockaddr_in): the ABI carries four
            // arguments, so the address length is implicitly 16 and flags are
            // not forwarded. The libc wrapper rejects non-zero flags.
            let (ip, port) = read_address(s, a[3], SOCKADDR_IN_BYTES as u64)?;
            let length = a[2].min(MAX_IO as u64) as usize;
            let bytes = user_bytes(s, a[1], length as u64)?;
            match crate::net::sendto(id, &bytes, ip, port) {
                Ok(count) => finish(s, i, Ok(count as i64)),
                Err(EAGAIN) if flags & O_NONBLOCK != 0 => Err(EAGAIN),
                Err(EAGAIN) => {
                    let (_, tx) = io_timeouts(id);
                    wait(s, i, flow, if tx == 0 { u64::MAX } else { tx })
                }
                Err(code) => finish(s, i, Err(code)),
            }
        }
        sys::RECVFROM => {
            // The original ABI has no destination-capacity argument. Writing a
            // 16-byte sockaddr_in to an arbitrary pointer can overrun a short
            // caller buffer, so a non-null address is refused. The safe call is
            // RECVFROM2; libc uses it and keeps the old entry point for callers
            // that only need the payload.
            if a[3] != 0 {
                return Err(EINVAL);
            }
            let (id, flags) = socket_id(s, leader, a[0])?;
            recvfrom_call(s, i, leader, flow, id, a[1], a[2].min(MAX_IO as u64) as usize, None, flags)
        }
        sys::RECVFROM2 => {
            let (id, flags) = socket_id(s, leader, a[0])?;
            let record = if a[3] == 0 { None } else { Some(a[3]) };
            recvfrom_call(s, i, leader, flow, id, a[1], a[2].min(MAX_IO as u64) as usize, record, flags)
        }
        sys::SHUTDOWN => {
            let (id, _) = socket_id(s, leader, a[0])?;
            if a[1] > SHUT_RDWR {
                return Err(EINVAL);
            }
            if local::is_local(id) {
                local::shutdown(id, a[1])?;
                s.wake_socket_waiters();
            } else {
                crate::net::shutdown(id, a[1])?;
            }
            Ok(0)
        }
        sys::GETSOCKNAME => {
            let (id, _) = socket_id(s, leader, a[0])?;
            if local::is_local(id) {
                let path = local::path(id);
                write_unix_address(s, a[1], a[2], path.as_deref())?;
                return Ok(0);
            }
            let (ip, port) = crate::net::local(id)?;
            write_address(s, a[1], a[2], ip, port)?;
            Ok(0)
        }
        sys::GETPEERNAME => {
            let (id, _) = socket_id(s, leader, a[0])?;
            if local::is_local(id) {
                let path = local::peer_path(id);
                write_unix_address(s, a[1], a[2], path.as_deref())?;
                return Ok(0);
            }
            let (ip, port) = crate::net::peer(id)?;
            write_address(s, a[1], a[2], ip, port)?;
            Ok(0)
        }
        sys::SETSOCKOPT => {
            let (id, _) = socket_id(s, leader, a[0])?;
            let (level, option) = (a[1], a[2]);
            if level != SOL_SOCKET {
                // TCP_NODELAY has no equivalent in this stack; accepting it
                // would claim a behaviour that does not exist.
                return Err(EOPNOTSUPP);
            }
            match option {
                SO_RCVTIMEO | SO_SNDTIMEO => {
                    let bytes = user_bytes(s, a[3], 16)?;
                    let seconds = i64::from_le_bytes(bytes[0..8].try_into().expect("8 bytes"));
                    let nanos = i64::from_le_bytes(bytes[8..16].try_into().expect("8 bytes"));
                    if seconds < 0 || !(0..1_000_000_000).contains(&nanos) {
                        return Err(EINVAL);
                    }
                    let millis = (seconds as u64).saturating_mul(1000).saturating_add((nanos as u64).div_ceil(1_000_000));
                    let (mut rx, mut tx) = io_timeouts(id);
                    if option == SO_RCVTIMEO {
                        rx = millis;
                    } else {
                        tx = millis;
                    }
                    crate::net::set_timeout(id, rx, tx)?;
                    Ok(0)
                }
                SO_REUSEADDR => Ok(0),
                SO_ERROR => Err(EINVAL),
                _ => Err(EOPNOTSUPP),
            }
        }
        sys::GETSOCKOPT => {
            let (id, _) = socket_id(s, leader, a[0])?;
            let (level, option) = (a[1], a[2]);
            if level != SOL_SOCKET {
                return Err(EOPNOTSUPP);
            }
            match option {
                // POSIX: report and clear the socket's pending error. NSPR (and
                // every other portable runtime) reads this to finish a
                // nonblocking connect; without it a successful connect looks
                // like a failure.
                SO_ERROR => {
                    let error = crate::net::take_error(id)?;
                    user_output(s, a[3], 4, &(error as i32).to_le_bytes())?;
                    Ok(0)
                }
                _ => Err(EOPNOTSUPP),
            }
        }
        sys::POLL => poll(s, i, leader, flow, a),
        sys::SENDMSG => sendmsg(s, i, leader, flow, a),
        sys::RECVMSG => recvmsg(s, i, leader, flow, a),
        sys::RESOLVE => {
            // Name resolution sends a UDP query from kernel state; it is network
            // authority in its own right. Without this check a restricted content
            // process could exfiltrate data or probe the network by resolving
            // names even though it holds no socket and no broker-granted handle.
            if !network_permitted(s, leader) {
                return Err(EACCES);
            }
            let name = user_bytes(s, a[0], a[1])?;
            let name = core::str::from_utf8(&name).map_err(|_| EINVAL)?;
            if a[1] == 0 || a[1] > 253 {
                return Err(EINVAL);
            }
            if !s.tasks[leader].space.as_ref().ok_or(EFAULT)?.validate(a[2], 4, true) {
                return Err(EFAULT);
            }
            match crate::net::resolve(name) {
                Ok(address) => {
                    user_output(s, a[2], 4, &address)?;
                    finish(s, i, Ok(0))
                }
                Err(EAGAIN) => wait(s, i, flow, RESOLVE_TIMEOUT_MS),
                Err(code) => finish(s, i, Err(code)),
            }
        }
        sys::NET_INFO => {
            // The interface report names the MAC address, IPv4 address, gateway
            // and resolver. That is network configuration, not a local resource:
            // a restricted content process must not enumerate it without the
            // same authority a socket would require. Refuse before composing
            // any response.
            if !network_permitted(s, leader) {
                return Err(EACCES);
            }
            let text = crate::net::config_text();
            if text.len() as u64 > a[1] {
                return Err(-34); // ERANGE
            }
            user_output(s, a[0], a[1], text.as_bytes()).map(|_| text.len() as i64)
        }
        _ => Err(ENOSYS),
    }
}

/// Sends `bytes` on socket `id`, honouring `O_NONBLOCK` and the send timeout.
/// Shared by SEND, sendmsg and plain `write` on a socket descriptor.
pub(super) fn send_bytes(
    s: &mut Scheduler,
    i: usize,
    leader: usize,
    flow: &mut Flow,
    id: u32,
    bytes: &[u8],
    flags: u32,
) -> Result<i64, i64> {
    let sent = if local::is_local(id) { local::send(id, bytes) } else { crate::net::send(id, bytes) };
    match sent {
        Ok(count) => {
            if local::is_local(id) {
                s.wake_socket_waiters();
            }
            finish(s, i, Ok(count as i64))
        }
        Err(EAGAIN) if flags & O_NONBLOCK != 0 => Err(EAGAIN),
        Err(EAGAIN) => {
            let (_, tx) = io_timeouts(id);
            wait(s, i, flow, if tx == 0 { u64::MAX } else { tx })
        }
        Err(code) => {
            // A send whose peer has gone generates SIGPIPE unless the caller
            // suppressed it with MSG_NOSIGNAL.
            if code == EPIPE && flags & netabi::MSG_NOSIGNAL == 0 {
                s.raise(leader, super::signal::SIGPIPE);
            }
            finish(s, i, Err(code))
        }
    }
}

#[allow(clippy::too_many_arguments)] // mirrors the recvfrom() argument list
fn recvfrom_call(
    s: &mut Scheduler,
    i: usize,
    leader: usize,
    flow: &mut Flow,
    id: u32,
    address: u64,
    length: usize,
    source: Option<u64>,
    flags: u32,
) -> Result<i64, i64> {
    let mut capacity = SOCKADDR_IN_BYTES;
    if let Some(record) = source {
        // Read the caller's capacity before receiving. A short buffer must be
        // rejected before the datagram is consumed, not after it is lost.
        let raw = user_bytes(s, record, RECVFROM2_ADDRESS_BYTES as u64)?;
        capacity = u32::from_le_bytes(raw[0..4].try_into().expect("four bytes")) as usize;
        if capacity < 2 {
            return Err(EINVAL);
        }
        capacity = capacity.min(SOCKADDR_IN_BYTES);
        // The record is read and written by this call. Validate every byte the
        // success path will write *before* consuming a datagram: a read-only
        // record must fail without silently discarding the packet. The old
        // path wrote the capacity and then discovered the write fault after
        // `net::recvfrom` had already removed the datagram from the socket.
        if !s.tasks[leader].space.as_ref().ok_or(EFAULT)?.validate(record, 8 + capacity, true) {
            return Err(EFAULT);
        }
    }
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(length).map_err(|_| ENOMEM)?;
    buffer.resize(length, 0);
    if !s.tasks[leader].space.as_ref().ok_or(EFAULT)?.validate(address, length, true) {
        return Err(EFAULT);
    }
    match crate::net::recvfrom(id, &mut buffer) {
        Ok((count, ip, port)) => {
            s.tasks[leader].space.as_ref().ok_or(EFAULT)?.copy_out(address, &buffer[..count]).map_err(|_| EFAULT)?;
            if let Some(record) = source {
                let mut output = [0u8; RECVFROM2_ADDRESS_BYTES];
                output[4..8].copy_from_slice(&(SOCKADDR_IN_BYTES as u32).to_le_bytes());
                output[8..10].copy_from_slice(&AF_INET.to_le_bytes());
                output[10..12].copy_from_slice(&port.to_be_bytes());
                output[12..16].copy_from_slice(&ip);
                // Only `capacity` address bytes are exposed; the rest of the
                // record stays inside the kernel's full-size buffer.
                user_output(s, record, RECVFROM2_ADDRESS_BYTES as u64, &output[..8 + capacity])?;
            }
            finish(s, i, Ok(count as i64))
        }
        Err(EAGAIN) if flags & O_NONBLOCK != 0 => Err(EAGAIN),
        Err(EAGAIN) => {
            let (rx, _) = io_timeouts(id);
            wait(s, i, flow, if rx == 0 { u64::MAX } else { rx })
        }
        Err(code) => finish(s, i, Err(code)),
    }
}

#[allow(clippy::too_many_arguments)] // mirrors the recvfrom() argument list
fn recv_into(
    s: &mut Scheduler,
    i: usize,
    leader: usize,
    flow: &mut Flow,
    id: u32,
    address: u64,
    length: usize,
    flags: u32,
) -> Result<i64, i64> {
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(length).map_err(|_| ENOMEM)?;
    buffer.resize(length, 0);
    if !s.tasks[leader].space.as_ref().ok_or(EFAULT)?.validate(address, length, true) {
        return Err(EFAULT);
    }
    let received =
        if local::is_local(id) { local::recv(id, &mut buffer) } else { crate::net::recv(id, &mut buffer).map(|count| (count, Vec::new())) };
    match received {
        Ok((count, unreceivable)) => {
            // A reader without a control buffer cannot receive descriptors that
            // travelled with its bytes; they are closed, as POSIX specifies.
            for desc in unreceivable {
                s.files.release(desc);
            }
            if local::is_local(id) {
                s.release_sockets();
            }
            s.tasks[leader].space.as_ref().ok_or(EFAULT)?.copy_out(address, &buffer[..count]).map_err(|_| EFAULT)?;
            finish(s, i, Ok(count as i64))
        }
        Err(EAGAIN) if flags & O_NONBLOCK != 0 => Err(EAGAIN),
        Err(EAGAIN) => {
            let (rx, _) = io_timeouts(id);
            wait(s, i, flow, if rx == 0 { u64::MAX } else { rx })
        }
        Err(code) => finish(s, i, Err(code)),
    }
}

/// The parts of a `struct msghdr` (x86-64 layout, 56 bytes) this ABI uses.
/// The address and the incoming `msg_flags` are not consumed: a connected
/// AF_UNIX socket has no destination address to report.
struct MsgHeader {
    iov: u64,
    iov_len: u64,
    control: u64,
    control_len: u64,
}

fn read_msg_header(s: &Scheduler, leader: usize, address: u64) -> Result<MsgHeader, i64> {
    if address == 0 {
        return Err(EFAULT);
    }
    let mut raw = [0u8; netabi::MSGHDR_BYTES];
    s.tasks[leader].space.as_ref().ok_or(EFAULT)?.copy_in(address, &mut raw).map_err(|_| EFAULT)?;
    let word = |at: usize| u64::from_le_bytes(raw[at..at + 8].try_into().expect("eight bytes"));
    Ok(MsgHeader { iov: word(16), iov_len: word(24), control: word(32), control_len: word(40) })
}

fn write_u32(s: &Scheduler, leader: usize, address: u64, value: u32) -> Result<(), i64> {
    s.tasks[leader].space.as_ref().ok_or(EFAULT)?.copy_out(address, &value.to_le_bytes()).map_err(|_| EFAULT)
}

/// How many descriptors a receive control buffer can carry. A null control
/// pointer with a non-zero length is not a usable buffer: treating it as one
/// would install descriptors the caller can never learn or close.
fn control_capacity(control: u64, control_len: u64) -> usize {
    if control == 0 || control_len < netabi::CMSG_HEADER_BYTES as u64 {
        return 0;
    }
    (((control_len as usize) - netabi::CMSG_HEADER_BYTES) / 4).min(netabi::MAX_PASS_FDS)
}

/// Reads the iovec array and returns `(address, length)` pairs, rejecting an
/// array longer than the ABI allows and a total above one transfer.
fn gather_iovecs(s: &Scheduler, leader: usize, base: u64, count: u64, write: bool) -> Result<Vec<(u64, usize)>, i64> {
    if count > netabi::MAX_IOV as u64 {
        return Err(EMSGSIZE);
    }
    if count == 0 {
        return Ok(Vec::new());
    }
    let bytes = count as usize * netabi::IOVEC_BYTES;
    let raw = user_bytes(s, base, bytes as u64)?;
    let mut total = 0usize;
    let mut ranges = Vec::new();
    ranges.try_reserve_exact(count as usize).map_err(|_| ENOMEM)?;
    for chunk in raw.as_chunks::<{ netabi::IOVEC_BYTES }>().0 {
        let address = u64::from_le_bytes(chunk[0..8].try_into().expect("eight bytes"));
        let length = u64::from_le_bytes(chunk[8..16].try_into().expect("eight bytes"));
        let length = usize::try_from(length).map_err(|_| EMSGSIZE)?;
        total = total.checked_add(length).ok_or(EMSGSIZE)?;
        if total > MAX_IO {
            return Err(EMSGSIZE);
        }
        if length != 0 && !s.tasks[leader].space.as_ref().ok_or(EFAULT)?.validate(address, length, write) {
            return Err(EFAULT);
        }
        ranges.push((address, length));
    }
    Ok(ranges)
}

/// Parses `SCM_RIGHTS` control messages into descriptor numbers. Level and type
/// combinations this kernel does not implement are refused rather than ignored.
fn parse_rights(s: &Scheduler, base: u64, length: u64) -> Result<Vec<u32>, i64> {
    if length == 0 {
        return Ok(Vec::new());
    }
    if length > 1024 || base == 0 {
        return Err(EINVAL);
    }
    let raw = user_bytes(s, base, length)?;
    let mut fds = Vec::new();
    // Each descriptor takes at least four bytes of control data, so the
    // control length bounds the array; reserve it fallibly instead of letting
    // a hostile `sendmsg` abort the kernel on allocation failure.
    fds.try_reserve_exact((length as usize) / 4).map_err(|_| ENOMEM)?;
    let mut offset = 0usize;
    while offset + netabi::CMSG_HEADER_BYTES <= raw.len() {
        let header_len = u64::from_le_bytes(raw[offset..offset + 8].try_into().expect("eight bytes"));
        let level = i32::from_le_bytes(raw[offset + 8..offset + 12].try_into().expect("four bytes"));
        let kind = i32::from_le_bytes(raw[offset + 12..offset + 16].try_into().expect("four bytes"));
        let Ok(header_len) = usize::try_from(header_len) else { return Err(EINVAL) };
        // A hostile cmsg_len can be near usize::MAX. Check the addition before
        // slicing, or the wrapped value would pass the bound test and panic in
        // the slice expression instead of returning EINVAL.
        let Some(end) = offset.checked_add(header_len) else { return Err(EINVAL) };
        if header_len < netabi::CMSG_HEADER_BYTES || end > raw.len() {
            return Err(EINVAL);
        }
        if level != netabi::SOL_SOCKET_LEVEL || kind != netabi::SCM_RIGHTS {
            return Err(EOPNOTSUPP);
        }
        let data = &raw[offset + netabi::CMSG_HEADER_BYTES..end];
        if !data.len().is_multiple_of(4) {
            return Err(EINVAL);
        }
        for word in data.as_chunks::<4>().0 {
            if fds.len() == netabi::MAX_PASS_FDS {
                return Err(EMSGSIZE);
            }
            fds.push(u32::from_le_bytes([word[0], word[1], word[2], word[3]]));
        }
        // Ancillary records are aligned to the native word size.
        offset = end.checked_add(7).ok_or(EINVAL)? & !7;
    }
    Ok(fds)
}

fn sendmsg(s: &mut Scheduler, i: usize, leader: usize, flow: &mut Flow, a: [u64; 4]) -> Result<i64, i64> {
    let (id, flags) = socket_id(s, leader, a[0])?;
    let flags = call_flags(flags, a[2])?;
    let header = read_msg_header(s, leader, a[1])?;
    let ranges = gather_iovecs(s, leader, header.iov, header.iov_len, false)?;
    let mut data = Vec::new();
    let total: usize = ranges.iter().map(|(_, length)| *length).sum();
    data.try_reserve_exact(total).map_err(|_| ENOMEM)?;
    for (address, length) in ranges {
        if length != 0 {
            data.extend_from_slice(&user_bytes(s, address, length as u64)?);
        }
    }
    let fds = parse_rights(s, header.control, header.control_len)?;
    if !local::is_local(id) {
        if !fds.is_empty() {
            return Err(EOPNOTSUPP);
        }
        return match crate::net::send(id, &data) {
            Ok(count) => finish(s, i, Ok(count as i64)),
            Err(EAGAIN) if flags & O_NONBLOCK != 0 => Err(EAGAIN),
            Err(EAGAIN) => {
                let (_, tx) = io_timeouts(id);
                wait(s, i, flow, if tx == 0 { u64::MAX } else { tx })
            }
            Err(code) => finish(s, i, Err(code)),
        };
    }
    if fds.len() > netabi::MAX_PASS_FDS {
        return Err(EMSGSIZE);
    }
    // Take one reference per descriptor before the send; a failed send puts
    // every one of them back.
    let mut references: Vec<stoat_fd::DescId> = Vec::new();
    references.try_reserve_exact(fds.len()).map_err(|_| ENOMEM)?;
    for fd in fds {
        let table = s.tasks[leader].fds.as_deref().ok_or(EBADF)?;
        let Ok(entry) = table.get(u64::from(fd)) else {
            for desc in references.drain(..) {
                s.files.release(desc);
            }
            return Err(EBADF);
        };
        if !s.files.retain(entry.desc) {
            for desc in references.drain(..) {
                s.files.release(desc);
            }
            return Err(EBADF);
        }
        references.push(entry.desc);
    }
    let sent = local::sendmsg(id, &data, &references);
    match sent {
        Ok(count) => {
            s.wake_socket_waiters();
            finish(s, i, Ok(count as i64))
        }
        Err(error) => {
            for desc in references {
                s.files.release(desc);
            }
            s.release_sockets();
            match error {
                EAGAIN if flags & O_NONBLOCK != 0 => Err(EAGAIN),
                EAGAIN => {
                    let (_, tx) = io_timeouts(id);
                    wait(s, i, flow, if tx == 0 { u64::MAX } else { tx })
                }
                code => {
                    if code == EPIPE && flags & netabi::MSG_NOSIGNAL == 0 {
                        s.raise(leader, super::signal::SIGPIPE);
                    }
                    finish(s, i, Err(code))
                }
            }
        }
    }
}

fn recvmsg(s: &mut Scheduler, i: usize, leader: usize, flow: &mut Flow, a: [u64; 4]) -> Result<i64, i64> {
    let (id, flags) = socket_id(s, leader, a[0])?;
    let flags = call_flags(flags, a[2])?;
    let header = read_msg_header(s, leader, a[1])?;
    let ranges = gather_iovecs(s, leader, header.iov, header.iov_len, true)?;
    let total: usize = ranges.iter().map(|(_, length)| *length).sum();
    if !local::is_local(id) {
        let mut buffer = Vec::new();
        buffer.try_reserve_exact(total).map_err(|_| ENOMEM)?;
        buffer.resize(total, 0);
        return match crate::net::recv(id, &mut buffer) {
            Ok(count) => {
                copy_into_iovecs(s, leader, &ranges, &buffer[..count])?;
                finish(s, i, Ok(count as i64))
            }
            Err(EAGAIN) if flags & O_NONBLOCK != 0 => Err(EAGAIN),
            Err(EAGAIN) => {
                let (rx, _) = io_timeouts(id);
                wait(s, i, flow, if rx == 0 { u64::MAX } else { rx })
            }
            Err(code) => finish(s, i, Err(code)),
        };
    }
    let capacity = control_capacity(header.control, header.control_len);
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(total).map_err(|_| ENOMEM)?;
    buffer.resize(total, 0);
    // Reserve before taking bytes or descriptors off the socket queue. If this
    // allocation fails after `local::recvmsg` succeeds, the queue references
    // would be dropped without ever reaching the fd table.
    let mut installed: Vec<i32> = Vec::new();
    installed.try_reserve_exact(capacity).map_err(|_| ENOMEM)?;
    match local::recvmsg(id, &mut buffer) {
        Ok((count, descs)) => {
            // Bytes and descriptors have left the queue: from here every exit
            // either hands them to the caller or releases them, never leaks.
            let mut lost = false;
            for desc in descs {
                if installed.len() == capacity {
                    // More descriptors than the control buffer holds: the
                    // excess is closed and reported with MSG_CTRUNC.
                    s.files.release(desc);
                    lost = true;
                    continue;
                }
                // Passing a descriptor is not a way to widen the receiver's
                // sandbox. A file or directory outside the receiver's policy is
                // dropped exactly like an over-capacity right: no number is
                // installed, the queue reference is released, and the caller
                // only sees MSG_CTRUNC. Pipes, sockets, consoles and shared
                // memory carry no path and are unaffected.
                let outside_policy = match super::current_sandbox(s) {
                    Some(policy) => matches!(
                        s.files.get(desc).map(|description| &description.object),
                        Some(Object::File { path } | Object::Dir { path }) if !policy.permits_read(path)
                    ),
                    None => false,
                };
                if outside_policy {
                    s.files.release(desc);
                    lost = true;
                    continue;
                }
                let Scheduler { files, tasks, .. } = s;
                let bound = match tasks[leader].fds.as_deref_mut() {
                    Some(table) => stoat_fd::bind(files, table, desc, false).ok(),
                    None => None,
                };
                match bound {
                    Some(fd) => {
                        // `bind` took the table's own reference; the one the
                        // queue held is no longer needed. Dropping it here is
                        // what lets the last close free the description.
                        files.release(desc);
                        installed.push(fd as i32);
                    }
                    // No room in the receiving table: close what was sent
                    // rather than keep an unreachable reference.
                    None => {
                        files.release(desc);
                        lost = true;
                    }
                }
            }
            let written = (|| {
                copy_into_iovecs(s, leader, &ranges, &buffer[..count])?;
                write_rights(s, leader, a[1], &header, &installed)?;
                // The peer address is not reported for an unnamed AF_UNIX peer.
                write_u32(s, leader, a[1] + 8, 0)?;
                write_u32(s, leader, a[1] + 48, if lost { netabi::MSG_CTRUNC } else { 0 })
            })();
            if let Err(error) = written {
                // The caller will never learn these descriptor numbers, so
                // close them again instead of leaving them installed.
                for fd in installed {
                    let Scheduler { files, tasks, .. } = s;
                    if let Some(table) = tasks[leader].fds.as_deref_mut() {
                        let _ = stoat_fd::close(files, table, fd as u64);
                    }
                }
                s.release_sockets();
                return Err(error);
            }
            s.release_sockets();
            finish(s, i, Ok(count as i64))
        }
        Err(EAGAIN) if flags & O_NONBLOCK != 0 => Err(EAGAIN),
        Err(EAGAIN) => {
            let (rx, _) = io_timeouts(id);
            wait(s, i, flow, if rx == 0 { u64::MAX } else { rx })
        }
        Err(code) => finish(s, i, Err(code)),
    }
}

fn copy_into_iovecs(s: &Scheduler, leader: usize, ranges: &[(u64, usize)], data: &[u8]) -> Result<(), i64> {
    let space = s.tasks[leader].space.as_ref().ok_or(EFAULT)?;
    let mut offset = 0usize;
    for &(address, length) in ranges {
        if offset >= data.len() {
            break;
        }
        let count = length.min(data.len() - offset);
        if count != 0 {
            space.copy_out(address, &data[offset..offset + count]).map_err(|_| EFAULT)?;
        }
        offset += count;
    }
    Ok(())
}

/// Writes one `SOL_SOCKET`/`SCM_RIGHTS` record into the caller's control buffer
/// and updates `msg_controllen` to the length actually used. A buffer too small
/// for every descriptor receives as many as fit; the caller then sets
/// `MSG_CTRUNC`.
fn write_rights(s: &Scheduler, leader: usize, msghdr: u64, header: &MsgHeader, fds: &[i32]) -> Result<(), i64> {
    if header.control == 0 || header.control_len == 0 {
        return Ok(());
    }
    let room = control_capacity(header.control, header.control_len).min(fds.len());
    let used = if room == 0 { 0u64 } else { (netabi::CMSG_HEADER_BYTES + room * 4) as u64 };
    s.tasks[leader].space.as_ref().ok_or(EFAULT)?.copy_out(msghdr + 40, &used.to_le_bytes()).map_err(|_| EFAULT)?;
    if room == 0 {
        return Ok(());
    }
    let length = netabi::CMSG_HEADER_BYTES + room * 4;
    let mut record = Vec::new();
    record.try_reserve_exact(length).map_err(|_| ENOMEM)?;
    record.resize(length, 0);
    record[0..8].copy_from_slice(&(length as u64).to_le_bytes());
    record[8..12].copy_from_slice(&netabi::SOL_SOCKET_LEVEL.to_le_bytes());
    record[12..16].copy_from_slice(&netabi::SCM_RIGHTS.to_le_bytes());
    for (index, fd) in fds[..room].iter().enumerate() {
        let at = netabi::CMSG_HEADER_BYTES + index * 4;
        record[at..at + 4].copy_from_slice(&fd.to_le_bytes());
    }
    s.tasks[leader].space.as_ref().ok_or(EFAULT)?.copy_out(header.control, &record).map_err(|_| EFAULT)?;
    Ok(())
}

/// Receives into a user buffer on socket `id`; shared by RECV and plain `read`.
#[allow(clippy::too_many_arguments)]
pub(super) fn read_socket(
    s: &mut Scheduler,
    i: usize,
    leader: usize,
    flow: &mut Flow,
    id: u32,
    address: u64,
    length: usize,
    flags: u32,
) -> Result<i64, i64> {
    recv_into(s, i, leader, flow, id, address, length, flags)
}

fn poll(s: &mut Scheduler, i: usize, leader: usize, flow: &mut Flow, a: [u64; 4]) -> Result<i64, i64> {
    let count = a[1] as usize;
    if count > MAX_POLL_FDS {
        return Err(EINVAL);
    }
    let bytes = count * netabi::POLLFD_BYTES;
    if bytes != 0 && !s.tasks[leader].space.as_ref().ok_or(EFAULT)?.validate(a[0], bytes, true) {
        return Err(EFAULT);
    }
    let input = if bytes == 0 { Vec::new() } else { user_bytes(s, a[0], bytes as u64)? };
    let mut revents = [0i16; MAX_POLL_FDS];
    let mut ready = 0;
    for index in 0..count {
        let record = &input[index * 8..index * 8 + 8];
        let fd = i32::from_le_bytes(record[0..4].try_into().expect("4 bytes"));
        let events = i16::from_le_bytes(record[4..6].try_into().expect("2 bytes"));
        if fd < 0 {
            continue;
        }
        // One readiness rule for every object: sockets, pipes, consoles,
        // files and event counters all report through `event::readiness`.
        let result = super::event::readiness(s, leader, fd as u64, events);
        revents[index] = result;
        if result != 0 {
            ready += 1;
        }
    }
    let timeout = a[2] as i64;
    if ready == 0 && timeout == 0 {
        // Non-blocking check: report the zeroed array.
        for index in 0..count {
            let at = a[0] + (index * 8 + 6) as u64;
            user_output(s, at, 2, &0i16.to_le_bytes())?;
        }
        return finish(s, i, Ok(0));
    }
    if ready == 0 {
        let wait_ms = if timeout < 0 { u64::MAX } else { timeout as u64 };
        match wait(s, i, flow, wait_ms) {
            // A timeout is a successful poll that found nothing ready.
            Err(code) if code == ETIMEDOUT => return finish(s, i, Ok(0)),
            Err(code) => return Err(code),
            Ok(_) => {}
        }
        // On restart the array is examined again; nothing has been written.
        return Ok(0);
    }
    for (index, events) in revents.iter().enumerate().take(count) {
        let at = a[0] + (index * 8 + 6) as u64;
        user_output(s, at, 2, &events.to_le_bytes())?;
    }
    let _ = (POLLIN, POLLOUT, POLLHUP, SHUT_WR, SO_REUSEADDR);
    finish(s, i, Ok(ready as i64))
}
