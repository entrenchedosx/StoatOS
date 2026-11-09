/* The slow paths of the futex locks in lock.h. */
#include "lock.h"
#include <tiger/tiger.h>

/* A woken waiter takes the lock as "held, someone may still sleep" (2), so the
 * unlock that follows passes the wake-up on to the next sleeper. Taking it as 1
 * would lose a sleeper whenever three threads contend. */
void __lock_contended(__lock_t *lock)
{
    for (;;) {
        if (__atomic_exchange_n(lock, 2, __ATOMIC_ACQUIRE) == 0) {
            return;
        }
        __futex_wait(lock, 2, 0);
    }
}

static uint64_t now_ms(void)
{
    return tiger_monotonic_us() / 1000;
}

int __lock_timed(__lock_t *lock, long timeout_ms)
{
    if (__trylock(lock) == 0) {
        return 0;
    }
    uint64_t deadline = now_ms() + (uint64_t)(timeout_ms > 0 ? timeout_ms : 0);
    for (;;) {
        if (__atomic_exchange_n(lock, 2, __ATOMIC_ACQUIRE) == 0) {
            return 0;
        }
        uint64_t now = now_ms();
        if (now >= deadline) {
            return -1;
        }
        __futex_wait(lock, 2, (long)(deadline - now));
    }
}

int __rlock_timed(__rlock_t *r, long timeout_ms)
{
    uintptr_t self = __thread_token();
    if (__atomic_load_n(&r->owner, __ATOMIC_RELAXED) == self) {
        r->count++;
        return 0;
    }
    if (__lock_timed(&r->lock, timeout_ms) != 0) {
        return -1;
    }
    __atomic_store_n(&r->owner, self, __ATOMIC_RELAXED);
    r->count = 1;
    return 0;
}
