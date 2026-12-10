/*
 * POSIX threads for StoatOS, built on the kernel's THREAD_CREATE/JOIN and
 * FUTEX calls. Docs: docs/POSIX_COMPATIBILITY.md and docs/C_PROGRAMS.md.
 *
 * Limits that come from the kernel: at most 16 threads per process (15
 * besides the main thread), every thread has a 64 KiB stack unless the
 * attribute asks for more (then the library allocates it), and there is one
 * CPU, so threads interleave but never run in parallel.
 *
 * Not provided: cancellation (pthread_cancel reports ENOSYS), signals,
 * process-shared objects, robust and priority-protocol mutexes, scheduling
 * attributes, pthread_atfork.
 */
#ifndef _PTHREAD_H
#define _PTHREAD_H

#include <stoat/cdefs.h>
__BEGIN_DECLS

#include <limits.h>
#include <sched.h>
#include <stddef.h>
#include <time.h>

typedef unsigned long pthread_t;

typedef struct {
    int __detach;
    size_t __stack_size;  /* 0: the kernel's 64 KiB stack */
    void *__stack_base;   /* filled by pthread_getattr_np for the target thread */
} pthread_attr_t;

#define PTHREAD_CREATE_JOINABLE 0
#define PTHREAD_CREATE_DETACHED 1
#define PTHREAD_PROCESS_PRIVATE 0
#define PTHREAD_PROCESS_SHARED 1 /* accepted by no function: the kernel's futexes are process-local */

/* ---- mutexes ---- */
#define PTHREAD_MUTEX_NORMAL 0
#define PTHREAD_MUTEX_RECURSIVE 1
#define PTHREAD_MUTEX_ERRORCHECK 2
#define PTHREAD_MUTEX_DEFAULT PTHREAD_MUTEX_NORMAL

typedef struct {
    volatile unsigned __state; /* 0 free, 1 held, 2 held with sleepers */
    int __type;
    unsigned long __owner;
    unsigned __count;
} pthread_mutex_t;

typedef struct {
    int __type;
} pthread_mutexattr_t;

#define PTHREAD_MUTEX_INITIALIZER {0, PTHREAD_MUTEX_NORMAL, 0, 0}
#define PTHREAD_RECURSIVE_MUTEX_INITIALIZER_NP {0, PTHREAD_MUTEX_RECURSIVE, 0, 0}
#define PTHREAD_ERRORCHECK_MUTEX_INITIALIZER_NP {0, PTHREAD_MUTEX_ERRORCHECK, 0, 0}

/* ---- condition variables ---- */
typedef struct {
    volatile unsigned __sequence;
    volatile unsigned __waiters;
    int __clock;
    int __pad; /* keep pointer alignment for embedded C++ condition variables */
} pthread_cond_t;

typedef struct {
    int __clock;
} pthread_condattr_t;

#define PTHREAD_COND_INITIALIZER {0, 0, 0, 0}

/* ---- once, keys ---- */
typedef volatile unsigned pthread_once_t;
#define PTHREAD_ONCE_INIT 0

typedef unsigned pthread_key_t; /* PTHREAD_KEYS_MAX and PTHREAD_DESTRUCTOR_ITERATIONS: <limits.h> */

/* ---- read-write locks, barriers, spin locks ---- */
typedef struct {
    pthread_mutex_t __mutex;
    pthread_cond_t __readers_may_enter;
    pthread_cond_t __writer_may_enter;
    int __readers;
    int __writer;
    int __writers_waiting;
} pthread_rwlock_t;

typedef struct {
    int __unused;
} pthread_rwlockattr_t;

#define PTHREAD_RWLOCK_INITIALIZER {PTHREAD_MUTEX_INITIALIZER, PTHREAD_COND_INITIALIZER, PTHREAD_COND_INITIALIZER, 0, 0, 0}

typedef struct {
    pthread_mutex_t __mutex;
    pthread_cond_t __cond;
    unsigned __count;
    unsigned __arrived;
    unsigned __phase;
} pthread_barrier_t;

typedef struct {
    int __unused;
} pthread_barrierattr_t;

#define PTHREAD_BARRIER_SERIAL_THREAD (-1)

typedef volatile int pthread_spinlock_t;

/* ---- cancellation: states are recorded, pthread_cancel cannot succeed ---- */
#define PTHREAD_CANCEL_ENABLE 0
#define PTHREAD_CANCEL_DISABLE 1
#define PTHREAD_CANCEL_DEFERRED 0
#define PTHREAD_CANCEL_ASYNCHRONOUS 1
#define PTHREAD_CANCELED ((void *)-1)

/* ---- threads ---- */
int pthread_create(pthread_t *thread, const pthread_attr_t *attr, void *(*start)(void *), void *argument);
int pthread_join(pthread_t thread, void **result);
int pthread_detach(pthread_t thread);
_Noreturn void pthread_exit(void *result);
pthread_t pthread_self(void);
int pthread_equal(pthread_t a, pthread_t b);

int pthread_attr_init(pthread_attr_t *attr);
int pthread_attr_destroy(pthread_attr_t *attr);
int pthread_attr_setdetachstate(pthread_attr_t *attr, int state);
int pthread_attr_getdetachstate(const pthread_attr_t *attr, int *state);
int pthread_attr_setstacksize(pthread_attr_t *attr, size_t size);
int pthread_attr_getstacksize(const pthread_attr_t *attr, size_t *size);

int pthread_setname_np(pthread_t thread, const char *name);
int pthread_getname_np(pthread_t thread, char *name, size_t len);
int pthread_getattr_np(pthread_t thread, pthread_attr_t *attr);
int pthread_attr_getstack(const pthread_attr_t *attr, void **address, size_t *size);
int pthread_attr_getguardsize(const pthread_attr_t *attr, size_t *size);
int pthread_mutex_init(pthread_mutex_t *mutex, const pthread_mutexattr_t *attr);
int pthread_mutex_destroy(pthread_mutex_t *mutex);
int pthread_mutex_lock(pthread_mutex_t *mutex);
int pthread_mutex_trylock(pthread_mutex_t *mutex);
int pthread_mutex_timedlock(pthread_mutex_t *restrict mutex, const struct timespec *restrict deadline);
int pthread_mutex_unlock(pthread_mutex_t *mutex);
int pthread_mutexattr_init(pthread_mutexattr_t *attr);
int pthread_mutexattr_destroy(pthread_mutexattr_t *attr);
int pthread_mutexattr_settype(pthread_mutexattr_t *attr, int type);
int pthread_mutexattr_gettype(const pthread_mutexattr_t *attr, int *type);
int pthread_mutexattr_setpshared(pthread_mutexattr_t *attr, int shared);
int pthread_mutexattr_getpshared(const pthread_mutexattr_t *attr, int *shared);

int pthread_cond_init(pthread_cond_t *cond, const pthread_condattr_t *attr);
int pthread_cond_destroy(pthread_cond_t *cond);
int pthread_cond_wait(pthread_cond_t *restrict cond, pthread_mutex_t *restrict mutex);
int pthread_cond_timedwait(pthread_cond_t *restrict cond, pthread_mutex_t *restrict mutex, const struct timespec *restrict deadline);
int pthread_cond_signal(pthread_cond_t *cond);
int pthread_cond_broadcast(pthread_cond_t *cond);
int pthread_condattr_init(pthread_condattr_t *attr);
int pthread_condattr_destroy(pthread_condattr_t *attr);
int pthread_condattr_setclock(pthread_condattr_t *attr, clockid_t clock);
int pthread_condattr_getclock(const pthread_condattr_t *attr, clockid_t *clock);
int pthread_condattr_setpshared(pthread_condattr_t *attr, int shared);
int pthread_condattr_getpshared(const pthread_condattr_t *attr, int *shared);

int pthread_once(pthread_once_t *once, void (*init)(void));

int pthread_key_create(pthread_key_t *key, void (*destructor)(void *));
int pthread_key_delete(pthread_key_t key);
void *pthread_getspecific(pthread_key_t key);
int pthread_setspecific(pthread_key_t key, const void *value);

int pthread_rwlock_init(pthread_rwlock_t *lock, const pthread_rwlockattr_t *attr);
int pthread_rwlock_destroy(pthread_rwlock_t *lock);
int pthread_rwlock_rdlock(pthread_rwlock_t *lock);
int pthread_rwlock_tryrdlock(pthread_rwlock_t *lock);
int pthread_rwlock_wrlock(pthread_rwlock_t *lock);
int pthread_rwlock_trywrlock(pthread_rwlock_t *lock);
int pthread_rwlock_unlock(pthread_rwlock_t *lock);

int pthread_barrier_init(pthread_barrier_t *barrier, const pthread_barrierattr_t *attr, unsigned count);
int pthread_barrier_destroy(pthread_barrier_t *barrier);
int pthread_barrier_wait(pthread_barrier_t *barrier);

int pthread_spin_init(pthread_spinlock_t *lock, int shared);
int pthread_spin_destroy(pthread_spinlock_t *lock);
int pthread_spin_lock(pthread_spinlock_t *lock);
int pthread_spin_trylock(pthread_spinlock_t *lock);
int pthread_spin_unlock(pthread_spinlock_t *lock);

int pthread_setcancelstate(int state, int *old_state);
int pthread_setcanceltype(int type, int *old_type);
void pthread_testcancel(void);
int pthread_cancel(pthread_t thread);


__END_DECLS

#endif
