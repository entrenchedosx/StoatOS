//! Fixed-capacity wait registrations. The scheduler supplies synchronisation;
//! enqueue and wake occur with interrupts masked, so wake-ups cannot be lost.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitError {
    Full,
    AlreadyWaiting,
}

#[derive(Clone, Copy)]
struct Entry {
    waiter: u64,
    event: u64,
}

pub struct WaitQueue<const N: usize> {
    entries: [Option<Entry>; N],
}

impl<const N: usize> Default for WaitQueue<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> WaitQueue<N> {
    pub const fn new() -> Self {
        Self { entries: [None; N] }
    }

    pub fn wait(&mut self, waiter: u64, event: u64) -> Result<(), WaitError> {
        if self.entries.iter().flatten().any(|entry| entry.waiter == waiter) {
            return Err(WaitError::AlreadyWaiting);
        }
        let slot = self.entries.iter_mut().find(|entry| entry.is_none()).ok_or(WaitError::Full)?;
        *slot = Some(Entry { waiter, event });
        Ok(())
    }

    pub fn cancel(&mut self, waiter: u64) {
        for entry in &mut self.entries {
            if entry.is_some_and(|entry| entry.waiter == waiter) {
                *entry = None;
            }
        }
    }

    pub fn wake_all(&mut self, event: u64, mut wake: impl FnMut(u64)) {
        for slot in &mut self.entries {
            if slot.is_some_and(|entry| entry.event == event) {
                let entry = slot.take().unwrap();
                wake(entry.waiter);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wakes_only_matching_event_and_consumes_registration() {
        let mut queue = WaitQueue::<4>::new();
        queue.wait(1, 8).unwrap();
        queue.wait(2, 9).unwrap();
        queue.wait(3, 8).unwrap();
        let mut woke = alloc::vec::Vec::new();
        queue.wake_all(8, |id| woke.push(id));
        assert_eq!(woke, [1, 3]);
        queue.wake_all(8, |_| panic!("double wake"));
        queue.wake_all(9, |id| woke.push(id));
        assert_eq!(woke, [1, 3, 2]);
    }

    #[test]
    fn capacity_duplicate_and_cancel_preserve_other_waiters() {
        let mut queue = WaitQueue::<2>::new();
        queue.wait(1, 7).unwrap();
        assert_eq!(queue.wait(1, 8), Err(WaitError::AlreadyWaiting));
        queue.wait(2, 7).unwrap();
        assert_eq!(queue.wait(3, 7), Err(WaitError::Full));
        queue.cancel(1);
        queue.wait(3, 9).unwrap();
        let mut woke = 0;
        queue.wake_all(7, |id| {
            assert_eq!(id, 2);
            woke += 1;
        });
        assert_eq!(woke, 1);
        queue.wake_all(9, |id| assert_eq!(id, 3));
    }
}
