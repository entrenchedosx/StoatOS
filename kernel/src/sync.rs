//! Kernel synchronisation primitives.
//!
//! TigerOS currently runs on a single processor, but the primitives are written
//! so they stay correct once more cores are brought online: locks are real
//! atomics-based spin locks, and acquiring one also masks interrupts so an
//! interrupt handler can never deadlock against the code it interrupted.

use core::cell::UnsafeCell;
use core::hint::spin_loop;
use core::mem::MaybeUninit;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use crate::arch;

/// Spin iterations after which a lock acquisition is declared a deadlock.
/// With interrupts masked on a uniprocessor a contended lock can never be
/// released, so this only fires on genuine bugs; it turns a silent hang into a
/// diagnosable panic naming the lock.
const DEADLOCK_SPINS: u64 = 100_000_000;

/// Mutual-exclusion lock that disables interrupts while held.
pub struct SpinLock<T> {
    name: &'static str,
    locked: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: access to `value` is serialised by the `locked` flag.
unsafe impl<T: Send> Sync for SpinLock<T> {}
// SAFETY: the lock owns its value; sending the lock sends the value.
unsafe impl<T: Send> Send for SpinLock<T> {}

/// RAII guard returned by [`SpinLock::lock`]. Releases the lock and restores
/// the previous interrupt state on drop.
pub struct SpinLockGuard<'a, T> {
    lock: &'a SpinLock<T>,
    irq_was_enabled: bool,
}

impl<T> SpinLock<T> {
    /// Creates an unlocked lock. `name` identifies it in deadlock reports.
    pub const fn new(name: &'static str, value: T) -> Self {
        Self { name, locked: AtomicBool::new(false), value: UnsafeCell::new(value) }
    }

    /// Acquires the lock, spinning until it is available.
    ///
    /// # Panics
    /// Panics if the lock cannot be acquired within [`DEADLOCK_SPINS`] attempts.
    pub fn lock(&self) -> SpinLockGuard<'_, T> {
        let irq_was_enabled = arch::interrupts_enabled();
        arch::disable_interrupts();
        let mut spins = 0u64;
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            spin_loop();
            spins += 1;
            if spins > DEADLOCK_SPINS {
                if irq_was_enabled {
                    arch::enable_interrupts();
                }
                panic!("deadlock: spin lock `{}` could not be acquired", self.name);
            }
        }
        SpinLockGuard { lock: self, irq_was_enabled }
    }

    /// Attempts to acquire the lock without spinning.
    pub fn try_lock(&self) -> Option<SpinLockGuard<'_, T>> {
        let irq_was_enabled = arch::interrupts_enabled();
        arch::disable_interrupts();
        if self
            .locked
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            Some(SpinLockGuard { lock: self, irq_was_enabled })
        } else {
            if irq_was_enabled {
                arch::enable_interrupts();
            }
            None
        }
    }

    /// Returns whether the lock is currently held.
    pub fn is_locked(&self) -> bool {
        self.locked.load(Ordering::Relaxed)
    }
}

impl<T> Deref for SpinLockGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: the guard proves exclusive access to the protected value.
        unsafe { &*self.lock.value.get() }
    }
}

impl<T> DerefMut for SpinLockGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: the guard proves exclusive access to the protected value.
        unsafe { &mut *self.lock.value.get() }
    }
}

impl<T> Drop for SpinLockGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.locked.store(false, Ordering::Release);
        if self.irq_was_enabled {
            arch::enable_interrupts();
        }
    }
}

const ONCE_UNINIT: u8 = 0;
const ONCE_RUNNING: u8 = 1;
const ONCE_READY: u8 = 2;

/// A value that is initialised exactly once and read-only afterwards.
pub struct Once<T> {
    state: AtomicU8,
    value: UnsafeCell<MaybeUninit<T>>,
}

// SAFETY: the value is written once before `state` becomes READY (release) and
// only shared immutably after readers observe READY (acquire).
unsafe impl<T: Send + Sync> Sync for Once<T> {}
// SAFETY: ownership of `T` moves with the cell.
unsafe impl<T: Send> Send for Once<T> {}

impl<T> Once<T> {
    /// Creates an empty cell.
    pub const fn new() -> Self {
        Self { state: AtomicU8::new(ONCE_UNINIT), value: UnsafeCell::new(MaybeUninit::uninit()) }
    }

    /// Returns the value if initialisation has completed.
    pub fn get(&self) -> Option<&T> {
        if self.state.load(Ordering::Acquire) == ONCE_READY {
            // SAFETY: READY implies the value was fully written.
            Some(unsafe { (*self.value.get()).assume_init_ref() })
        } else {
            None
        }
    }

    /// Initialises the cell with `value`. Returns the value back if the cell
    /// was already initialised (or is being initialised concurrently).
    pub fn set(&self, value: T) -> Result<(), T> {
        if self
            .state
            .compare_exchange(ONCE_UNINIT, ONCE_RUNNING, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return Err(value);
        }
        // SAFETY: we won the transition to RUNNING, so we have exclusive access.
        unsafe { (*self.value.get()).write(value) };
        self.state.store(ONCE_READY, Ordering::Release);
        Ok(())
    }

    /// Returns the value, initialising it with `init` on first use.
    ///
    /// Concurrent callers spin until the winner finishes; `init` must not
    /// recursively call `call_once` on the same cell.
    pub fn call_once(&self, init: impl FnOnce() -> T) -> &T {
        loop {
            match self.state.load(Ordering::Acquire) {
                ONCE_READY => break,
                ONCE_UNINIT => {
                    if self
                        .state
                        .compare_exchange(
                            ONCE_UNINIT,
                            ONCE_RUNNING,
                            Ordering::Acquire,
                            Ordering::Relaxed,
                        )
                        .is_ok()
                    {
                        // SAFETY: we won the transition to RUNNING.
                        unsafe { (*self.value.get()).write(init()) };
                        self.state.store(ONCE_READY, Ordering::Release);
                        break;
                    }
                }
                _ => spin_loop(),
            }
        }
        // SAFETY: loop exits only when the value is initialised.
        unsafe { (*self.value.get()).assume_init_ref() }
    }

    /// Returns the value, panicking with `what` if it was never initialised.
    pub fn expect(&self, what: &str) -> &T {
        match self.get() {
            Some(v) => v,
            None => panic!("{what} used before initialisation"),
        }
    }
}

impl<T> Default for Once<T> {
    fn default() -> Self {
        Self::new()
    }
}
