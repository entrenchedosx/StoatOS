/*
 * Futex-backed locks shared by the C library's own code and <pthread.h>.
 *
 * The kernel has one CPU and preempts threads on a timer, so a lock holder can
 * be descheduled at any point: a waiter must sleep, never spin. A lock is a
 * 32-bit word (0 free, 1 held, 2 held and a waiter may be asleep) and sleeping
 * uses FUTEX_WAIT / FUTEX_WAKE (docs/ABI.md).
 */
#ifndef STOAT_LIBC_LOCK_H
#define STOAT_LIBC_LOCK_H

#include "internal.h"

#define FUTEX_AGAIN (-11)    /* FUTEX_WAIT: the word no longer held the expected value */
#define FUTEX_TIMED_OUT (-110)

static inline long __futex_wait(volatile uint32_t *word, uint32_t expected, long timeout_ms)
{
    return stoat_syscall(STOAT_SYS_FUTEX_WAIT_50, (long)word, (long)expected, timeout_ms, 0);
}

static inline long __futex_wake(volatile uint32_t *word, long count)
{
    return stoat_syscall(STOAT_SYS_FUTEX_WAKE_51, (long)word, count, 0, 0);
}

typedef volatile uint32_t __lock_t;

void __lock_contended(__lock_t *lock);
/* Waits at most `timeout_ms` (at least 1 ms is used); returns 0 when the lock
 * was taken and -1 when the time ran out. */
int __lock_timed(__lock_t *lock, long timeout_ms);

static inline int __trylock(__lock_t *lock)
{
    uint32_t expected = 0;
    return __atomic_compare_exchange_n(lock, &expected, 1, 0, __ATOMIC_ACQUIRE, __ATOMIC_RELAXED) ? 0 : -1;
}

static inline void __lock(__lock_t *lock)
{
    if (__trylock(lock) != 0) {
        __lock_contended(lock);
    }
}

static inline void __unlock(__lock_t *lock)
{
    if (__atomic_exchange_n(lock, 0, __ATOMIC_RELEASE) == 2) {
        __futex_wake(lock, 1);
    }
}

/* One word of thread-local storage whose address differs in every thread: the
 * cheapest unique identity for "who owns this lock". It needs no start-up work,
 * so it also identifies threads that were not made by pthread_create. */
extern __thread char __stoat_thread_marker;

static inline uintptr_t __thread_token(void)
{
    return (uintptr_t)&__stoat_thread_marker;
}

/* A lock the owning thread may take again (stdio streams: flockfile). */
typedef struct {
    __lock_t lock;
    uintptr_t owner;
    unsigned count;
} __rlock_t;

int __rlock_timed(__rlock_t *lock, long timeout_ms);

static inline void __rlock(__rlock_t *r)
{
    uintptr_t self = __thread_token();
    if (__atomic_load_n(&r->owner, __ATOMIC_RELAXED) == self) {
        r->count++; /* only the owner can have stored its own token here */
        return;
    }
    __lock(&r->lock);
    __atomic_store_n(&r->owner, self, __ATOMIC_RELAXED);
    r->count = 1;
}

static inline int __rtrylock(__rlock_t *r)
{
    uintptr_t self = __thread_token();
    if (__atomic_load_n(&r->owner, __ATOMIC_RELAXED) == self) {
        r->count++;
        return 0;
    }
    if (__trylock(&r->lock) != 0) {
        return -1;
    }
    __atomic_store_n(&r->owner, self, __ATOMIC_RELAXED);
    r->count = 1;
    return 0;
}

static inline void __runlock(__rlock_t *r)
{
    if (--r->count == 0) {
        __atomic_store_n(&r->owner, 0, __ATOMIC_RELAXED);
        __unlock(&r->lock);
    }
}

#endif
