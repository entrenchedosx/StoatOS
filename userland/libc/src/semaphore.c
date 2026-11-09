/* <semaphore.h>: unnamed counting semaphores over a futex word. */
#include "lock.h"
#include <limits.h>
#include <semaphore.h>
#include <time.h>

int sem_init(sem_t *sem, int shared, unsigned value)
{
    if (shared) {
        errno = ENOSYS; /* the kernel's futexes are process-local */
        return -1;
    }
    if (value > SEM_VALUE_MAX) {
        errno = EINVAL;
        return -1;
    }
    sem->__value = value;
    sem->__waiters = 0;
    return 0;
}

int sem_destroy(sem_t *sem)
{
    (void)sem;
    return 0;
}

int sem_getvalue(sem_t *restrict sem, int *restrict value)
{
    *value = (int)__atomic_load_n(&sem->__value, __ATOMIC_SEQ_CST);
    return 0;
}

int sem_trywait(sem_t *sem)
{
    unsigned value = __atomic_load_n(&sem->__value, __ATOMIC_RELAXED);
    while (value > 0) {
        if (__atomic_compare_exchange_n(&sem->__value, &value, value - 1, 0, __ATOMIC_ACQUIRE, __ATOMIC_RELAXED)) {
            return 0;
        }
    }
    errno = EAGAIN;
    return -1;
}

/* A waiter announces itself before it sleeps, and sem_post wakes only when
 * someone has: a post that sees no waiter changed the value before any later
 * sleep compares it, so the sleep returns at once. */
static int wait_until(sem_t *sem, const struct timespec *deadline)
{
    for (;;) {
        if (sem_trywait(sem) == 0) {
            return 0;
        }
        long timeout = 0;
        if (deadline) {
            struct timespec now;
            clock_gettime(CLOCK_REALTIME, &now);
            long long ns = (long long)(deadline->tv_sec - now.tv_sec) * 1000000000LL + (deadline->tv_nsec - now.tv_nsec);
            if (ns <= 0) {
                errno = ETIMEDOUT;
                return -1;
            }
            long long ms = (ns + 999999) / 1000000;
            timeout = ms > 0x7fffffffLL ? 0x7fffffffL : (long)ms;
        }
        __atomic_fetch_add(&sem->__waiters, 1, __ATOMIC_SEQ_CST);
        __futex_wait(&sem->__value, 0, timeout);
        __atomic_fetch_sub(&sem->__waiters, 1, __ATOMIC_SEQ_CST);
    }
}

int sem_wait(sem_t *sem)
{
    return wait_until(sem, NULL);
}

int sem_timedwait(sem_t *restrict sem, const struct timespec *restrict deadline)
{
    if (!deadline || deadline->tv_nsec < 0 || deadline->tv_nsec >= 1000000000L) {
        errno = EINVAL;
        return -1;
    }
    return wait_until(sem, deadline);
}

int sem_post(sem_t *sem)
{
    unsigned value = __atomic_load_n(&sem->__value, __ATOMIC_RELAXED);
    do {
        if (value == SEM_VALUE_MAX) {
            errno = EOVERFLOW;
            return -1;
        }
    } while (!__atomic_compare_exchange_n(&sem->__value, &value, value + 1, 0, __ATOMIC_SEQ_CST, __ATOMIC_RELAXED));
    if (__atomic_load_n(&sem->__waiters, __ATOMIC_SEQ_CST) != 0) {
        __futex_wake(&sem->__value, 1);
    }
    return 0;
}
