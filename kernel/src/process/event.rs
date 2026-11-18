//! Event-driven I/O (ABI 1.11): event counters (`EVENTFD`) and a readiness set
//! (`EPOLL_CREATE`, `EPOLL_CTL`, `EPOLL_WAIT`).
//!
//! Both objects are ordinary descriptors, so they are inherited, duplicated and
//! released by the same rules as every other description; the kernel frees the
//! counter or the registration table when the last description goes away. A
//! readiness set records descriptor *numbers* of the process that created it
//! and is refused to any other process, because a descriptor number only means
//! something inside one process's table.
//!
//! [`readiness`] is the single place that answers "is this descriptor ready?".
//! `POLL` and `EPOLL_WAIT` both use it, so a pipe, a console, a socket, a
//! regular file and an event counter all report through the same rules instead
//! of each having its own private notion.

use alloc::vec::Vec;

use super::posix::Flow;
use super::{Scheduler, State, local, user_output};
use crate::sync::SpinLock;
use crate::time;
use tiger_fd::{DescId, Object};
use tiger_protocol::abi::{
    errno::*,
    event as ev,
    net::{POLLERR, POLLHUP, POLLIN, POLLNVAL, POLLOUT},
    open::{O_NONBLOCK, O_RDWR},
    syscall as sys,
};

const MAX_COUNTERS: usize = 64;
const MAX_SETS: usize = 32;
const MAX_REGISTRATIONS: usize = 128;
/// Slot index bits in an id; the rest is the slot's generation, so a stale id
/// from a freed counter can never address the counter that reused its slot.
const SLOT_BITS: u32 = 8;
const SLOT_MASK: u32 = (1 << SLOT_BITS) - 1;
/// Generation bits that fit above the slot index; a generation of zero would
/// make every id alias the first occupancy of its slot.
const GENERATION_MASK: u32 = 0x00FF_FFFF;

struct Counter {
    generation: u32,
    active: bool,
    value: u64,
    semaphore: bool,
}

#[derive(Clone, Copy)]
struct Registration {
    fd: u64,
    /// The open-file description the number named when it was registered. A
    /// descriptor number can be closed and reused for an unrelated object; the
    /// registration belongs to the description, so a mismatch means it is stale.
    desc: DescId,
    events: u32,
    data: u64,
    /// Readiness reported by the previous scan, for edge-triggered entries.
    last: u32,
}

struct Set {
    generation: u32,
    active: bool,
    /// PID of the process whose descriptor numbers the registrations name.
    owner: u64,
    entries: Vec<Registration>,
}

/// A timer descriptor. Deadlines are in milliseconds of uptime, the resolution
/// the scheduler tick and the calibrated clock both provide.
struct Timer {
    generation: u32,
    active: bool,
    /// Milliseconds between expirations; zero means one-shot.
    interval_ms: u64,
    /// Uptime deadline of the next expiration, or `u64::MAX` when disarmed.
    next_ms: u64,
    /// Expirations accumulated since the last read.
    pending: u64,
}

static COUNTERS: SpinLock<Vec<Counter>> = SpinLock::new("eventfd", Vec::new());
static SETS: SpinLock<Vec<Set>> = SpinLock::new("epoll", Vec::new());
static TIMERS: SpinLock<Vec<Timer>> = SpinLock::new("timerfd", Vec::new());

fn pack(index: usize, generation: u32) -> u32 {
    ((generation & GENERATION_MASK) << SLOT_BITS) | index as u32
}

fn split(id: u32) -> (usize, u32) {
    ((id & SLOT_MASK) as usize, id >> SLOT_BITS)
}

/// The generation a reused slot starts with.
fn next_generation(previous: u32) -> u32 {
    let next = (previous + 1) & GENERATION_MASK;
    if next == 0 { 1 } else { next }
}

/// Creates an event counter and returns its id.
pub(super) fn create(value: u64, semaphore: bool) -> Result<u32, i64> {
    let mut table = COUNTERS.lock();
    if let Some(index) = table.iter().position(|counter| !counter.active) {
        let generation = next_generation(table[index].generation);
        table[index] = Counter { generation, active: true, value, semaphore };
        return Ok(pack(index, generation));
    }
    if table.len() >= MAX_COUNTERS {
        return Err(ENFILE);
    }
    table.try_reserve(1).map_err(|_| ENOMEM)?;
    let index = table.len();
    table.push(Counter { generation: 1, active: true, value, semaphore });
    Ok(pack(index, 1))
}

/// Frees a counter's slot. Called when its last description is released.
pub(super) fn release_counter(id: u32) {
    let (index, generation) = split(id);
    let mut table = COUNTERS.lock();
    if let Some(counter) = table.get_mut(index)
        && counter.active
        && counter.generation == generation
    {
        counter.active = false;
        counter.value = 0;
    }
}

/// Current count, if the id is live.
pub(super) fn count(id: u32) -> Option<u64> {
    let (index, generation) = split(id);
    let table = COUNTERS.lock();
    let counter = table.get(index)?;
    (counter.active && counter.generation == generation).then_some(counter.value)
}

/// Reads and resets a counter. `None` means it is zero, so a blocking caller
/// must sleep; a semaphore counter returns one and leaves the rest.
pub(super) fn take(id: u32) -> Result<Option<u64>, i64> {
    let (index, generation) = split(id);
    let mut table = COUNTERS.lock();
    let Some(counter) = table.get_mut(index).filter(|counter| counter.active && counter.generation == generation) else {
        return Err(EBADF);
    };
    if counter.value == 0 {
        return Ok(None);
    }
    let value = if counter.semaphore {
        counter.value -= 1;
        1
    } else {
        core::mem::take(&mut counter.value)
    };
    Ok(Some(value))
}

/// Adds to a counter. `EAGAIN` means the addition would overflow.
pub(super) fn add(id: u32, value: u64) -> Result<(), i64> {
    if value == u64::MAX {
        return Err(EINVAL);
    }
    let (index, generation) = split(id);
    let mut table = COUNTERS.lock();
    let Some(counter) = table.get_mut(index).filter(|counter| counter.active && counter.generation == generation) else {
        return Err(EBADF);
    };
    let Some(sum) = counter.value.checked_add(value) else { return Err(EAGAIN) };
    if sum == u64::MAX {
        return Err(EAGAIN);
    }
    counter.value = sum;
    Ok(())
}

/// Creates a disarmed timer descriptor and returns its id.
pub(super) fn create_timer() -> Result<u32, i64> {
    let mut table = TIMERS.lock();
    if let Some(index) = table.iter().position(|timer| !timer.active) {
        let generation = next_generation(table[index].generation);
        table[index] = Timer { generation, active: true, interval_ms: 0, next_ms: u64::MAX, pending: 0 };
        return Ok(pack(index, generation));
    }
    if table.len() >= MAX_COUNTERS {
        return Err(ENFILE);
    }
    table.try_reserve(1).map_err(|_| ENOMEM)?;
    let index = table.len();
    table.push(Timer { generation: 1, active: true, interval_ms: 0, next_ms: u64::MAX, pending: 0 });
    Ok(pack(index, 1))
}

/// Frees a timer's slot when its last description is released.
pub(super) fn release_timer(id: u32) {
    let (index, generation) = split(id);
    let mut table = TIMERS.lock();
    if let Some(timer) = table.get_mut(index)
        && timer.active
        && timer.generation == generation
    {
        timer.active = false;
        timer.next_ms = u64::MAX;
        timer.pending = 0;
    }
}

/// Counts every expiration that happened up to `now`. A periodic timer keeps its
/// phase: the next deadline advances by whole intervals, so a late reader does
/// not drift the timer.
fn elapse(timer: &mut Timer, now: u64) {
    if timer.next_ms == u64::MAX || now < timer.next_ms {
        return;
    }
    if timer.interval_ms == 0 {
        timer.pending = timer.pending.saturating_add(1);
        timer.next_ms = u64::MAX;
        return;
    }
    let count = (now - timer.next_ms) / timer.interval_ms + 1;
    timer.pending = timer.pending.saturating_add(count);
    timer.next_ms = timer.next_ms.saturating_add(count.saturating_mul(timer.interval_ms));
}

fn live_timer(table: &mut [Timer], id: u32) -> Result<&mut Timer, i64> {
    let (index, generation) = split(id);
    table.get_mut(index).filter(|timer| timer.active && timer.generation == generation).ok_or(EBADF)
}

/// Arms or disarms a timer. `value_ms == 0` disarms it; an absolute value is a
/// deadline on the same uptime timeline, not an interval from now.
pub(super) fn arm_timer(id: u32, interval_ms: u64, value_ms: u64, absolute: bool) -> Result<(), i64> {
    let now = time::uptime_ms();
    let mut table = TIMERS.lock();
    let timer = live_timer(&mut table, id)?;
    timer.pending = 0;
    if value_ms == 0 {
        timer.interval_ms = 0;
        timer.next_ms = u64::MAX;
        return Ok(());
    }
    timer.interval_ms = interval_ms;
    timer.next_ms = if absolute { value_ms } else { now.saturating_add(value_ms) };
    Ok(())
}

/// Reads and clears the accumulated expirations. `None` means none happened yet,
/// so a blocking reader has to wait for [`timer_deadline`].
pub(super) fn read_timer(id: u32) -> Result<Option<u64>, i64> {
    let now = time::uptime_ms();
    let mut table = TIMERS.lock();
    let timer = live_timer(&mut table, id)?;
    elapse(timer, now);
    if timer.pending == 0 {
        return Ok(None);
    }
    Ok(Some(core::mem::take(&mut timer.pending)))
}

/// The next deadline of a live timer, if it is armed. Used to park a blocking
/// `read` until the timer can fire.
pub(super) fn timer_deadline(id: u32) -> Option<u64> {
    let (index, generation) = split(id);
    let table = TIMERS.lock();
    let timer = table.get(index).filter(|timer| timer.active && timer.generation == generation)?;
    (timer.next_ms != u64::MAX).then_some(timer.next_ms)
}

/// Advances every live timer to `now` and reports whether at least one
/// expiration happened. The scheduler calls this once per turn: a timer that
/// fires must wake the tasks sleeping in `poll`, `epoll_wait` or a blocking
/// `read`, because nothing else interrupts those sleeps. Advancing here means a
/// periodic timer does not stay permanently due, and a reader still finds the
/// full count in [`read_timer`].
pub(super) fn advance_timers(now: u64) -> bool {
    let mut table = TIMERS.lock();
    let mut expired = false;
    for timer in table.iter_mut().filter(|timer| timer.active) {
        let before = timer.pending;
        elapse(timer, now);
        expired |= timer.pending != before;
    }
    expired
}

/// Whether a timer has an expiration to report, counting everything that has
/// happened by now. This is the `poll`/`epoll` answer, so a timer registered in
/// a readiness set wakes a waiter without any extra notification mechanism.
pub(super) fn timer_ready(id: u32) -> bool {
    let now = time::uptime_ms();
    let (index, generation) = split(id);
    let mut table = TIMERS.lock();
    let Some(timer) = table.get_mut(index).filter(|timer| timer.active && timer.generation == generation) else {
        return false;
    };
    elapse(timer, now);
    timer.pending != 0
}

/// The remaining time and interval of a live timer, in milliseconds and whole
/// seconds/nanoseconds, for `TIMERFD_GETTIME`.
pub(super) fn timer_status(id: u32) -> Result<(u64, u64), i64> {
    let now = time::uptime_ms();
    let (index, generation) = split(id);
    let mut table = TIMERS.lock();
    let Some(timer) = table.get_mut(index).filter(|timer| timer.active && timer.generation == generation) else {
        return Err(EBADF);
    };
    elapse(timer, now);
    let remaining = if timer.next_ms == u64::MAX { 0 } else { timer.next_ms.saturating_sub(now) };
    Ok((remaining, timer.interval_ms))
}

fn create_set(owner: u64) -> Result<u32, i64> {
    let mut table = SETS.lock();
    if let Some(index) = table.iter().position(|set| !set.active) {
        let generation = next_generation(table[index].generation);
        table[index] = Set { generation, active: true, owner, entries: Vec::new() };
        return Ok(pack(index, generation));
    }
    if table.len() >= MAX_SETS {
        return Err(ENFILE);
    }
    table.try_reserve(1).map_err(|_| ENOMEM)?;
    let index = table.len();
    table.push(Set { generation: 1, active: true, owner, entries: Vec::new() });
    Ok(pack(index, 1))
}

pub(super) fn release_set(id: u32) {
    let (index, generation) = split(id);
    let mut table = SETS.lock();
    if let Some(set) = table.get_mut(index)
        && set.active
        && set.generation == generation
    {
        set.active = false;
        set.entries = Vec::new();
    }
}

/// Reports the readiness of one descriptor of `leader`'s table. Error and
/// hangup conditions are always reported, whatever `want` asks for, as `poll`
/// and `epoll` both require. `POLLNVAL` means the number names no open
/// description.
pub(super) fn readiness(s: &Scheduler, leader: usize, fd: u64, want: i16) -> i16 {
    let all = want | POLLERR | POLLHUP | POLLNVAL;
    let Some(table) = s.tasks.get(leader).and_then(|task| task.fds.as_deref()) else { return POLLNVAL };
    let Ok(entry) = table.get(fd) else { return POLLNVAL };
    let Some(description) = s.files.get(entry.desc) else { return POLLNVAL };
    let stdin_len = s.tasks[leader].stdin_len;
    let mut ready = 0i16;
    match description.object {
        Object::ConsoleIn => {
            if stdin_len != 0 {
                ready |= POLLIN;
            }
        }
        Object::ConsoleOut { .. } => ready |= POLLOUT,
        // A regular file or a directory never blocks a read or a write.
        Object::File { .. } | Object::Dir { .. } => ready |= POLLIN | POLLOUT,
        Object::PipeRead { pipe } => {
            if let Some((len, _, writers)) = s.files.pipe_state(pipe) {
                if len != 0 || writers == 0 {
                    ready |= POLLIN;
                }
                if writers == 0 {
                    ready |= POLLHUP;
                }
            } else {
                ready |= POLLHUP;
            }
        }
        Object::PipeWrite { pipe } => {
            if let Some((len, readers, _)) = s.files.pipe_state(pipe) {
                if readers == 0 {
                    ready |= POLLERR;
                } else if len < tiger_fd::PIPE_CAPACITY {
                    ready |= POLLOUT;
                }
            } else {
                ready |= POLLERR;
            }
        }
        Object::Socket { id } => {
            ready |=
                if local::is_local(id) { local::ready(id, all).unwrap_or(POLLERR) } else { crate::net::ready(id, all).unwrap_or(POLLERR) };
        }
        Object::Event { id } => {
            if count(id).unwrap_or(0) != 0 {
                ready |= POLLIN;
            }
            if count(id).is_some_and(|value| value < u64::MAX - 1) {
                ready |= POLLOUT;
            }
        }
        Object::Timer { id } => {
            if timer_ready(id) {
                ready |= POLLIN;
            }
        }
        // A shared-memory object is reached through its mapping, and an epoll
        // descriptor cannot itself be polled.
        Object::Shm { .. } | Object::Epoll { .. } => ready |= POLLNVAL,
        // /dev/urandom always has bytes and /dev/null accepts both directions.
        Object::Random | Object::Null => ready |= POLLIN | POLLOUT,
    }
    ready & all
}

fn open_object(s: &mut Scheduler, leader: usize, object: Object, flags: u32, cloexec: bool) -> Result<i64, i64> {
    let Scheduler { files, tasks, .. } = s;
    let table = tasks[leader].fds.as_deref_mut().ok_or(EBADF)?;
    tiger_fd::open(files, table, object, flags, cloexec).map(|fd| fd as i64)
}

/// `EVENTFD(initial, flags)`, `EPOLL_CREATE(flags)`, `EPOLL_CTL(...)` and
/// `EPOLL_WAIT(...)`.
pub(super) fn call(s: &mut Scheduler, i: usize, leader: usize, number: u64, a: [u64; 4], flow: &mut Flow) -> Result<i64, i64> {
    match number {
        sys::EVENTFD => {
            let allowed = ev::EFD_SEMAPHORE | ev::EFD_NONBLOCK | ev::EFD_CLOEXEC;
            if a[1] & !allowed != 0 {
                return Err(EINVAL);
            }
            // A value of `u64::MAX` would make every read ambiguous with a
            // counter that is one short of blocking forever.
            if a[0] == u64::MAX {
                return Err(EINVAL);
            }
            let id = create(a[0], a[1] & ev::EFD_SEMAPHORE != 0)?;
            let mode = if a[1] & ev::EFD_NONBLOCK != 0 { O_RDWR | O_NONBLOCK } else { O_RDWR };
            match open_object(s, leader, Object::Event { id }, mode, a[1] & ev::EFD_CLOEXEC != 0) {
                Ok(fd) => Ok(fd),
                Err(error) => {
                    release_counter(id);
                    Err(error)
                }
            }
        }
        sys::EPOLL_CREATE => {
            if a[0] & !ev::EPOLL_CLOEXEC != 0 {
                return Err(EINVAL);
            }
            let pid = s.tasks[leader].pid;
            let id = create_set(pid)?;
            match open_object(s, leader, Object::Epoll { id }, O_RDWR, a[0] & ev::EPOLL_CLOEXEC != 0) {
                Ok(fd) => Ok(fd),
                Err(error) => {
                    release_set(id);
                    Err(error)
                }
            }
        }
        sys::EPOLL_CTL => epoll_ctl(s, leader, a),
        sys::EPOLL_WAIT => epoll_wait(s, i, leader, flow, a),
        sys::TIMERFD_CREATE => timerfd_create(s, leader, a),
        sys::TIMERFD_SETTIME => timerfd_settime(s, leader, a),
        sys::TIMERFD_GETTIME => timerfd_gettime(s, leader, a),
        _ => Err(ENOSYS),
    }
}

/// `TIMERFD_CREATE(clock, flags)`: the descriptor is a real open-file
/// description, so `dup`, inheritance and `close` follow the usual rules. The
/// monotonic clock is the only one with a disciplined timeline here; claiming
/// `CLOCK_REALTIME` would mean rearming on every wall-clock step.
fn timerfd_create(s: &mut Scheduler, leader: usize, a: [u64; 4]) -> Result<i64, i64> {
    use tiger_protocol::abi::timer;
    if a[0] != timer::SUPPORTED_CLOCK {
        return Err(EINVAL);
    }
    if a[1] & !(timer::TFD_NONBLOCK | timer::TFD_CLOEXEC) != 0 {
        return Err(EINVAL);
    }
    let id = create_timer()?;
    let mode = if a[1] & timer::TFD_NONBLOCK != 0 { O_RDWR | O_NONBLOCK } else { O_RDWR };
    match open_object(s, leader, Object::Timer { id }, mode, a[1] & timer::TFD_CLOEXEC != 0) {
        Ok(fd) => Ok(fd),
        Err(error) => {
            release_timer(id);
            Err(error)
        }
    }
}

/// Reads one `itimerspec` record out of user memory and validates it. Both
/// nanoseconds fields must be below one second.
fn timer_spec(s: &Scheduler, leader: usize, pointer: u64) -> Result<(u64, u64, u64, u64), i64> {
    use tiger_protocol::abi::timer;
    let mut raw = [0u8; timer::SPEC_BYTES];
    s.tasks[leader].space.as_ref().ok_or(EFAULT)?.copy_in(pointer, &mut raw).map_err(|_| EFAULT)?;
    let field = |at: usize| u64::from_le_bytes(raw[at..at + 8].try_into().expect("eight bytes"));
    let interval_sec = field(0);
    let interval_nsec = field(8);
    let value_sec = field(16);
    let value_nsec = field(24);
    if interval_nsec >= timer::NANOS_PER_SEC || value_nsec >= timer::NANOS_PER_SEC {
        return Err(EINVAL);
    }
    Ok((interval_sec, interval_nsec, value_sec, value_nsec))
}

fn milliseconds(sec: u64, nanos: u64) -> Result<u64, i64> {
    // Round up: a timer asked for 1 ns must not become infinitely early. A
    // value at the top of the range cannot be represented, so refuse it rather
    // than wrap into a deadline in the past.
    let from_sec = sec.checked_mul(1000).ok_or(EINVAL)?;
    let from_nanos = nanos.div_ceil(1_000_000);
    from_sec.checked_add(from_nanos).ok_or(EINVAL)
}

/// `TIMERFD_SETTIME(fd, flags, spec)`.
fn timerfd_settime(s: &mut Scheduler, leader: usize, a: [u64; 4]) -> Result<i64, i64> {
    use tiger_protocol::abi::timer;
    if a[1] & !timer::TFD_TIMER_ABSTIME != 0 {
        return Err(EINVAL);
    }
    let id = {
        let table = s.tasks[leader].fds.as_deref().ok_or(EBADF)?;
        let object = s.files.get(table.get(a[0])?.desc).ok_or(EBADF)?.object.clone();
        let Object::Timer { id } = object else { return Err(EINVAL) };
        id
    };
    let (interval_sec, interval_nsec, value_sec, value_nsec) = timer_spec(s, leader, a[2])?;
    let interval_ms = milliseconds(interval_sec, interval_nsec)?;
    let value_ms = milliseconds(value_sec, value_nsec)?;
    arm_timer(id, interval_ms, value_ms, a[1] & timer::TFD_TIMER_ABSTIME != 0)?;
    Ok(0)
}

/// `TIMERFD_GETTIME(fd, out)`: remaining milliseconds until the next expiration
/// (zero when disarmed) and the configured interval, written as an
/// `itimerspec`. A timer already expired reports zero remaining time and keeps
/// its pending count; the next `read` still returns it.
fn timerfd_gettime(s: &mut Scheduler, leader: usize, a: [u64; 4]) -> Result<i64, i64> {
    use tiger_protocol::abi::timer;
    let id = {
        let table = s.tasks[leader].fds.as_deref().ok_or(EBADF)?;
        let object = s.files.get(table.get(a[0])?.desc).ok_or(EBADF)?.object.clone();
        let Object::Timer { id } = object else { return Err(EINVAL) };
        id
    };
    let (remaining_ms, interval_ms) = timer_status(id)?;
    let mut raw = [0u8; timer::SPEC_BYTES];
    let interval = [interval_ms / 1000, (interval_ms % 1000) * 1_000_000];
    let remaining = [remaining_ms / 1000, (remaining_ms % 1000) * 1_000_000];
    raw[0..8].copy_from_slice(&interval[0].to_le_bytes());
    raw[8..16].copy_from_slice(&interval[1].to_le_bytes());
    raw[16..24].copy_from_slice(&remaining[0].to_le_bytes());
    raw[24..32].copy_from_slice(&remaining[1].to_le_bytes());
    s.tasks[leader].space.as_ref().ok_or(EFAULT)?.copy_out(a[1], &raw).map_err(|_| EFAULT)?;
    Ok(0)
}

fn epoll_ctl(s: &mut Scheduler, leader: usize, a: [u64; 4]) -> Result<i64, i64> {
    let (set_id, op, fd) = (a[0], a[1], a[2]);
    let table = s.tasks[leader].fds.as_deref().ok_or(EBADF)?;
    let set_desc = table.get(set_id)?;
    let set_object = s.files.get(set_desc.desc).ok_or(EBADF)?.object.clone();
    let Object::Epoll { id } = set_object else { return Err(EINVAL) };
    let pid = s.tasks[leader].pid;
    // `fd` and `events/data` come as two words: the packed 12-byte record is
    // read from user memory only for ADD and MOD.
    let mut events = 0u32;
    let mut data = 0u64;
    if op != ev::EPOLL_CTL_DEL {
        let mut raw = [0u8; ev::EPOLL_EVENT_BYTES];
        s.tasks[leader].space.as_ref().ok_or(EFAULT)?.copy_in(a[3], &mut raw).map_err(|_| EFAULT)?;
        events = u32::from_le_bytes(raw[0..4].try_into().expect("four bytes"));
        data = u64::from_le_bytes(raw[4..12].try_into().expect("eight bytes"));
        let known = ev::EPOLLIN | ev::EPOLLOUT | ev::EPOLLERR | ev::EPOLLHUP | ev::EPOLLRDHUP | ev::EPOLLET | ev::EPOLLONESHOT;
        if events & !known != 0 {
            return Err(EINVAL);
        }
    }
    if i32::try_from(fd).map(|number| number >= 0) != Ok(true) {
        return Err(EBADF);
    }
    // The target must be an open descriptor of this process, and a readiness
    // set cannot be registered in itself or in another set.
    let target = table.get(fd)?;
    let target_object = s.files.get(target.desc).ok_or(EBADF)?.object.clone();
    if matches!(target_object, Object::Epoll { .. }) {
        return Err(EINVAL);
    }
    if matches!(target_object, Object::Shm { .. }) {
        return Err(EPERM);
    }
    let desc = target.desc;
    let mut sets = SETS.lock();
    let (index, generation) = split(id);
    let Some(set) = sets.get_mut(index).filter(|set| set.active && set.generation == generation) else {
        return Err(EBADF);
    };
    if set.owner != pid {
        return Err(EPERM);
    }
    // An entry for this number whose description is gone belongs to a closed
    // descriptor, not to the one now holding the number: forget it first.
    if let Some(position) = set.entries.iter().position(|entry| entry.fd == fd && entry.desc != desc) {
        set.entries.remove(position);
    }
    let existing = set.entries.iter().position(|entry| entry.fd == fd);
    match op {
        ev::EPOLL_CTL_ADD => {
            if existing.is_some() {
                return Err(EEXIST);
            }
            if set.entries.len() >= MAX_REGISTRATIONS {
                return Err(ENOSPC);
            }
            set.entries.try_reserve(1).map_err(|_| ENOMEM)?;
            set.entries.push(Registration { fd, desc, events, data, last: 0 });
        }
        ev::EPOLL_CTL_MOD => {
            let Some(position) = existing else { return Err(ENOENT) };
            // A new interest set starts a new edge history.
            set.entries[position] = Registration { fd, desc, events, data, last: 0 };
        }
        ev::EPOLL_CTL_DEL => {
            let Some(position) = existing else { return Err(ENOENT) };
            set.entries.remove(position);
        }
        _ => return Err(EINVAL),
    }
    Ok(0)
}

/// `EPOLL_WAIT(epfd, events, maxevents, timeout_ms)`: level-triggered by
/// default, edge-triggered for `EPOLLET` entries, with `EPOLLONESHOT`
/// disabling an entry after it is reported once. Returns the count of records
/// written, or 0 when the timeout expires.
fn epoll_wait(s: &mut Scheduler, i: usize, leader: usize, flow: &mut Flow, a: [u64; 4]) -> Result<i64, i64> {
    let max_events = a[2];
    if max_events == 0 || max_events > ev::MAX_EPOLL_EVENTS as u64 {
        return Err(EINVAL);
    }
    let table = s.tasks[leader].fds.as_deref().ok_or(EBADF)?;
    let set_desc = table.get(a[0])?;
    let Object::Epoll { id } = s.files.get(set_desc.desc).ok_or(EBADF)?.object.clone() else { return Err(EINVAL) };
    let pid = s.tasks[leader].pid;
    let bytes = max_events as usize * ev::EPOLL_EVENT_BYTES;
    if !s.tasks[leader].space.as_ref().ok_or(EFAULT)?.validate(a[1], bytes, true) {
        return Err(EFAULT);
    }
    // Scan under the readiness-set lock: registrations and their edge history
    // change together, and no other path takes that lock while holding a
    // socket or pipe lock.
    let mut output = Vec::new();
    output.try_reserve_exact(bytes).map_err(|_| ENOMEM)?;
    output.resize(bytes, 0);
    let mut ready = 0usize;
    let mut stale = Vec::new();
    {
        let mut sets = SETS.lock();
        let (index, generation) = split(id);
        let Some(set) = sets.get_mut(index).filter(|set| set.active && set.generation == generation) else {
            return Err(EBADF);
        };
        if set.owner != pid {
            return Err(EPERM);
        }
        for slot in 0..set.entries.len() {
            let entry = set.entries[slot];
            let current_desc = s.tasks[leader].fds.as_deref().and_then(|table| table.get(entry.fd).ok()).map(|fd| fd.desc);
            let report = if current_desc == Some(entry.desc) { readiness(s, leader, entry.fd, ev::mask(entry.events)) } else { POLLNVAL };
            if report & POLLNVAL != 0 {
                // The descriptor was closed: forget it, as epoll does.
                stale.push(slot);
                continue;
            }
            let current = ev::from_poll(report);
            let triggered = current != entry.last;
            if ev::EPOLLET & entry.events != 0 {
                set.entries[slot].last = current;
                if !triggered {
                    continue;
                }
            }
            if current & (entry.events | ev::EPOLLERR | ev::EPOLLHUP) == 0 {
                continue;
            }
            if ready == max_events as usize {
                continue;
            }
            let at = ready * ev::EPOLL_EVENT_BYTES;
            output[at..at + 4].copy_from_slice(&current.to_le_bytes());
            output[at + 4..at + 12].copy_from_slice(&entry.data.to_le_bytes());
            ready += 1;
            if ev::EPOLLONESHOT & entry.events != 0 {
                set.entries[slot].events = 0;
            }
        }
        for slot in stale.into_iter().rev() {
            set.entries.remove(slot);
        }
    }
    if ready == 0 {
        let timeout = a[3] as i64;
        if timeout == 0 {
            s.tasks[i].net_deadline = 0;
            return Ok(0);
        }
        let wait_ms = if timeout < 0 { u64::MAX } else { timeout as u64 };
        let now = time::uptime_ms();
        let deadline = if s.tasks[i].net_deadline == 0 { now.saturating_add(wait_ms) } else { s.tasks[i].net_deadline };
        if deadline != u64::MAX && now >= deadline {
            // A timeout is not an error for epoll_wait.
            s.tasks[i].net_deadline = 0;
            return Ok(0);
        }
        s.tasks[i].net_deadline = deadline;
        s.tasks[i].state = State::NetWait;
        flow.restart = true;
        return Ok(0);
    }
    s.tasks[i].net_deadline = 0;
    user_output(s, a[1], bytes as u64, &output)?;
    Ok(ready as i64)
}
