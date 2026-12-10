/*
 * POSIX threads over the kernel's thread and futex calls (ABI 1.0 numbers 46-51).
 *
 * The kernel creates a thread with its own trap frame, 64 KiB stack and TLS
 * block and releases the stack and TLS only when another thread calls
 * THREAD_JOIN. This layer adds what POSIX needs on top of that:
 *
 *  - a control record per thread (start routine, result, join/detach state),
 *    kept in the heap so that the result survives the thread's TLS;
 *  - the exit protocol: the last thread to finish ends the process with
 *    status 0 through exit(), so stdio is flushed and atexit handlers run;
 *  - recycling: the kernel slot of a detached thread is released by whoever
 *    calls pthread_create next, because nobody joins a detached thread;
 *  - optional larger stacks: the entry stub switches to a stack that the
 *    library allocated;
 *  - mutexes, condition variables, once, keys, read-write locks, barriers
 *    and spin locks over futex words.
 *
 * There is one CPU and the kernel preempts on a timer, so nothing here spins
 * except pthread_spin_lock, which yields each time it fails.
 */
#include "lock.h"
#include <limits.h>
#include <pthread.h>
#include <sched.h>
#include <stdlib.h>
#include <string.h>
#include <stoat/stoat.h>
#include <unistd.h>

#define KERNEL_STACK_BYTES 65536UL
#define MAX_STACK_BYTES (4UL << 20)

/* Thread states. A joinable thread that has finished waits for its joiner. */
#define T_JOINABLE 0u
#define T_DETACHED 1u
#define T_EXITED 2u

struct pthread {
    void *stack_top; /* must stay first: thread.S reads it */
    void *stack_base;
    size_t stack_size;
    void *(*start)(void *);
    void *argument;
    void *result;
    uint32_t state;
    uint32_t tid; /* the kernel's thread id, stored by the thread itself */
    char name[16]; /* POSIX thread name; the kernel does not publish it */
};

extern void __stoat_thread_entry(void);

static struct pthread main_thread;
static uint32_t live_threads = 1;
static __thread struct pthread *self_record;
static __thread int cancel_state, cancel_type;

static struct pthread *self(void)
{
    return self_record ? self_record : &main_thread;
}

pthread_t pthread_self(void)
{
    return (pthread_t)self();
}

int pthread_equal(pthread_t a, pthread_t b)
{
    return a == b;
}

/* ------------------------------------------------------------ time helpers */

static int bad_timespec(const struct timespec *t)
{
    return !t || t->tv_nsec < 0 || t->tv_nsec >= 1000000000L;
}

/* Milliseconds from now until `deadline` on `clock`, rounded up; 0 once it has passed. */
static long ms_until(const struct timespec *deadline, clockid_t clock)
{
    struct timespec now;
    if (clock_gettime(clock, &now) < 0) {
        return 0;
    }
    long long ns = (long long)(deadline->tv_sec - now.tv_sec) * 1000000000LL + (deadline->tv_nsec - now.tv_nsec);
    if (ns <= 0) {
        return 0;
    }
    long long ms = (ns + 999999) / 1000000;
    return ms > 0x7fffffffLL ? 0x7fffffffL : (long)ms;
}

/* ------------------------------------------------------------------ threads */

/* Detached threads that have finished or are about to: their kernel slots are
 * released (joined) by the next pthread_create. */
static struct {
    uint32_t tid;
    void *stack;
} zombies[PTHREAD_THREADS_MAX];
static unsigned zombie_count;
static __lock_t zombie_lock;

static long kernel_join(uint32_t tid)
{
    return stoat_syscall(STOAT_SYS_THREAD_JOIN_48, tid, 0, 0, 0);
}

static void reap_detached(void)
{
    if (__atomic_load_n(&zombie_count, __ATOMIC_RELAXED) == 0) {
        return;
    }
    __typeof__(zombies) batch;
    __lock(&zombie_lock);
    unsigned n = zombie_count;
    memcpy(batch, zombies, n * sizeof batch[0]);
    zombie_count = 0;
    __unlock(&zombie_lock);
    for (unsigned i = 0; i < n; i++) {
        kernel_join(batch[i].tid); /* waits for the few instructions the thread has left */
        free(batch[i].stack);
    }
}

static void run_key_destructors(void);

_Noreturn void pthread_exit(void *result)
{
    struct pthread *t = self();
    run_key_destructors();
    t->result = result;
    if (__atomic_sub_fetch(&live_threads, 1, __ATOMIC_SEQ_CST) == 0) {
        exit(0); /* the last thread ends the process normally */
    }
    if (t != &main_thread) {
        uint32_t joinable = T_JOINABLE;
        if (!__atomic_compare_exchange_n(&t->state, &joinable, T_EXITED, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) {
            /* Detached: nobody will join, so leave the slot for the reaper and
             * free the record now. */
            uint32_t tid = (uint32_t)stoat_syscall(STOAT_SYS_GETTID_49, 0, 0, 0, 0);
            void *stack = t->stack_base;
            free(t);
            __lock(&zombie_lock);
            if (zombie_count < PTHREAD_THREADS_MAX) {
                zombies[zombie_count].tid = tid;
                zombies[zombie_count].stack = stack;
                zombie_count++;
            }
            __unlock(&zombie_lock);
        }
    }
    stoat_syscall(STOAT_SYS_THREAD_EXIT_47, 0, 0, 0, 0);
    for (;;) {
    }
}

/* Called from thread.S on the new thread's stack. */
_Noreturn __attribute__((used)) void __stoat_thread_main(struct pthread *t);

_Noreturn void __stoat_thread_main(struct pthread *t)
{
    self_record = t;
    __atomic_store_n(&t->tid, (uint32_t)stoat_syscall(STOAT_SYS_GETTID_49, 0, 0, 0, 0), __ATOMIC_RELEASE);
    pthread_exit(t->start(t->argument));
}

int pthread_create(pthread_t *thread, const pthread_attr_t *attr, void *(*start)(void *), void *argument)
{
    if (!start) {
        return EINVAL;
    }
    reap_detached();
    struct pthread *t = calloc(1, sizeof *t);
    if (!t) {
        return EAGAIN;
    }
    size_t stack = attr ? attr->__stack_size : 0;
    if (stack > KERNEL_STACK_BYTES) {
        stack = (stack + 15) & ~(size_t)15;
        t->stack_base = malloc(stack);
        if (!t->stack_base) {
            free(t);
            return EAGAIN;
        }
        t->stack_top = (char *)t->stack_base + stack;
        t->stack_size = stack;
    } else {
        t->stack_size = KERNEL_STACK_BYTES;
    }
    t->start = start;
    t->argument = argument;
    t->state = attr && attr->__detach ? T_DETACHED : T_JOINABLE;
    __atomic_add_fetch(&live_threads, 1, __ATOMIC_SEQ_CST);
    /* The new thread may run, finish and (when detached) free `t` before this
     * call returns: nothing touches `t` after THREAD_CREATE succeeds. */
    *thread = (pthread_t)t;
    long tid = stoat_syscall(STOAT_SYS_THREAD_CREATE_46, (long)__stoat_thread_entry, (long)t, 0, 0);
    if (tid == -ENOMEM) {
        reap_detached(); /* a detached thread may have finished meanwhile */
        tid = stoat_syscall(STOAT_SYS_THREAD_CREATE_46, (long)__stoat_thread_entry, (long)t, 0, 0);
    }
    if (tid < 0) {
        __atomic_sub_fetch(&live_threads, 1, __ATOMIC_SEQ_CST);
        free(t->stack_base);
        free(t);
        return tid == -ENOMEM ? EAGAIN : (int)-tid;
    }
    return 0;
}

/* The thread stores its own id as its first act; a thread id passed to another
 * thread before then has to wait for it. */
static uint32_t thread_id(struct pthread *t)
{
    uint32_t tid;
    while ((tid = __atomic_load_n(&t->tid, __ATOMIC_ACQUIRE)) == 0) {
        sched_yield();
    }
    return tid;
}

int pthread_join(pthread_t thread, void **result)
{
    struct pthread *t = (struct pthread *)thread;
    if (t == self()) {
        return EDEADLK;
    }
    if (t == &main_thread || __atomic_load_n(&t->state, __ATOMIC_ACQUIRE) == T_DETACHED) {
        return EINVAL;
    }
    long status = kernel_join(thread_id(t)); /* sleeps until the thread has gone; releases its stack and TLS */
    if (status < 0) {
        return (int)-status;
    }
    if (result) {
        *result = t->result;
    }
    free(t->stack_base);
    free(t);
    return 0;
}

int pthread_detach(pthread_t thread)
{
    struct pthread *t = (struct pthread *)thread;
    if (t == &main_thread) {
        return EINVAL;
    }
    uint32_t state = T_JOINABLE;
    if (__atomic_compare_exchange_n(&t->state, &state, T_DETACHED, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) {
        return 0;
    }
    if (state != T_EXITED) {
        return EINVAL; /* already detached */
    }
    long status = kernel_join(thread_id(t)); /* it finished before being detached: release it now */
    if (status < 0) {
        return (int)-status;
    }
    free(t->stack_base);
    free(t);
    return 0;
}

int pthread_attr_init(pthread_attr_t *attr)
{
    attr->__detach = PTHREAD_CREATE_JOINABLE;
    attr->__stack_size = 0;
    attr->__stack_base = NULL;
    return 0;
}

int pthread_attr_destroy(pthread_attr_t *attr)
{
    (void)attr;
    return 0;
}

int pthread_attr_setdetachstate(pthread_attr_t *attr, int state)
{
    if (state != PTHREAD_CREATE_JOINABLE && state != PTHREAD_CREATE_DETACHED) {
        return EINVAL;
    }
    attr->__detach = state;
    return 0;
}

int pthread_attr_getdetachstate(const pthread_attr_t *attr, int *state)
{
    *state = attr->__detach;
    return 0;
}

/* Every thread gets at least 64 KiB; a larger request is served from the heap. */
int pthread_attr_setstacksize(pthread_attr_t *attr, size_t size)
{
    if (size < PTHREAD_STACK_MIN || size > MAX_STACK_BYTES) {
        return EINVAL;
    }
    attr->__stack_size = size;
    return 0;
}

int pthread_attr_getstacksize(const pthread_attr_t *attr, size_t *size)
{
    *size = attr->__stack_size > KERNEL_STACK_BYTES ? attr->__stack_size : KERNEL_STACK_BYTES;
    return 0;
}

/* Cancellation cannot be delivered (there are no signals and no interruptible
 * waits), so the states are only recorded. */
int pthread_setcancelstate(int state, int *old)
{
    if (state != PTHREAD_CANCEL_ENABLE && state != PTHREAD_CANCEL_DISABLE) {
        return EINVAL;
    }
    if (old) {
        *old = cancel_state;
    }
    cancel_state = state;
    return 0;
}

int pthread_setcanceltype(int type, int *old)
{
    if (type != PTHREAD_CANCEL_DEFERRED && type != PTHREAD_CANCEL_ASYNCHRONOUS) {
        return EINVAL;
    }
    if (old) {
        *old = cancel_type;
    }
    cancel_type = type;
    return 0;
}

void pthread_testcancel(void)
{
}

int pthread_cancel(pthread_t thread)
{
    (void)thread;
    return ENOSYS;
}

/* ------------------------------------------------------------------ mutexes */

static int owned_by_caller(const pthread_mutex_t *m)
{
    return __atomic_load_n(&m->__owner, __ATOMIC_RELAXED) == __thread_token();
}

static void take_ownership(pthread_mutex_t *m, unsigned count)
{
    __atomic_store_n(&m->__owner, __thread_token(), __ATOMIC_RELAXED);
    m->__count = count;
}

int pthread_setname_np(pthread_t thread, const char *name)
{
    struct pthread *t = (struct pthread *)thread;
    if (!t || !name) {
        return EINVAL;
    }
    strncpy(t->name, name, sizeof t->name - 1);
    t->name[sizeof t->name - 1] = '\0';
    return 0;
}

int pthread_getname_np(pthread_t thread, char *name, size_t len)
{
    struct pthread *t = (struct pthread *)thread;
    if (!t || !name || len < sizeof t->name) {
        return ERANGE;
    }
    memcpy(name, t->name, sizeof t->name);
    return 0;
}

int pthread_getattr_np(pthread_t thread, pthread_attr_t *attr)
{
    struct pthread *t = (struct pthread *)thread;
    if (!attr || !t) {
        return EINVAL;
    }
    attr->__stack_size = t->stack_size ? t->stack_size : KERNEL_STACK_BYTES;
    if (t->stack_base) {
        attr->__stack_base = t->stack_base;
        return 0;
    }
    /* The kernel owns the main thread's stack and does not publish its base.
     * Derive a conservative 64 KiB window from the current frame. */
    char marker;
    uintptr_t frame = (uintptr_t)&marker;
    uintptr_t top = frame & ~(uintptr_t)0xfff;
    attr->__stack_base = (void *)(top > KERNEL_STACK_BYTES ? top - KERNEL_STACK_BYTES : 0);
    return 0;
}

int pthread_attr_getstack(const pthread_attr_t *attr, void **address, size_t *size)
{
    if (!attr) {
        return EINVAL;
    }
    if (attr->__stack_base) {
        if (address) *address = attr->__stack_base;
        if (size) *size = attr->__stack_size;
        return 0;
    }
    struct pthread *t = self();
    if (t->stack_base) {
        if (address) *address = t->stack_base;
        if (size) *size = t->stack_size;
        return 0;
    }
    char marker;
    uintptr_t frame = (uintptr_t)&marker;
    uintptr_t top = frame & ~(uintptr_t)0xfff;
    uintptr_t base = top > KERNEL_STACK_BYTES ? top - KERNEL_STACK_BYTES : 0;
    if (address) *address = (void *)base;
    if (size) *size = KERNEL_STACK_BYTES;
    return 0;
}

int pthread_attr_getguardsize(const pthread_attr_t *attr, size_t *size)
{
    (void)attr;
    /* Rust's Unix stack-overflow handler refuses to install an alternate
     * signal stack when the thread attributes claim there is no guard page.
     * StoatOS stack mappings are page-aligned; report the page-sized guard
     * that the kernel's thread teardown protects. */
    if (size) *size = 4096;
    return 0;
}

int pthread_mutex_init(pthread_mutex_t *m, const pthread_mutexattr_t *attr)
{
    m->__state = 0;
    m->__type = attr ? attr->__type : PTHREAD_MUTEX_DEFAULT;
    m->__owner = 0;
    m->__count = 0;
    return 0;
}

int pthread_mutex_destroy(pthread_mutex_t *m)
{
    return m->__state != 0 ? EBUSY : 0;
}

int pthread_mutex_lock(pthread_mutex_t *m)
{
    switch (m->__type) {
    case PTHREAD_MUTEX_NORMAL:
        __lock(&m->__state);
        return 0;
    case PTHREAD_MUTEX_ERRORCHECK:
        if (owned_by_caller(m)) {
            return EDEADLK;
        }
        __lock(&m->__state);
        take_ownership(m, 1);
        return 0;
    case PTHREAD_MUTEX_RECURSIVE:
        if (owned_by_caller(m)) {
            if (m->__count == UINT_MAX) {
                return EAGAIN;
            }
            m->__count++;
            return 0;
        }
        __lock(&m->__state);
        take_ownership(m, 1);
        return 0;
    default:
        return EINVAL;
    }
}

int pthread_mutex_trylock(pthread_mutex_t *m)
{
    switch (m->__type) {
    case PTHREAD_MUTEX_NORMAL:
        return __trylock(&m->__state) == 0 ? 0 : EBUSY;
    case PTHREAD_MUTEX_ERRORCHECK:
        if (owned_by_caller(m)) {
            return EBUSY;
        }
        break;
    case PTHREAD_MUTEX_RECURSIVE:
        if (owned_by_caller(m)) {
            if (m->__count == UINT_MAX) {
                return EAGAIN;
            }
            m->__count++;
            return 0;
        }
        break;
    default:
        return EINVAL;
    }
    if (__trylock(&m->__state) != 0) {
        return EBUSY;
    }
    take_ownership(m, 1);
    return 0;
}

int pthread_mutex_timedlock(pthread_mutex_t *restrict m, const struct timespec *restrict deadline)
{
    if (bad_timespec(deadline)) {
        return EINVAL;
    }
    switch (m->__type) {
    case PTHREAD_MUTEX_NORMAL:
        return __lock_timed(&m->__state, ms_until(deadline, CLOCK_REALTIME)) == 0 ? 0 : ETIMEDOUT;
    case PTHREAD_MUTEX_ERRORCHECK:
        if (owned_by_caller(m)) {
            return EDEADLK;
        }
        break;
    case PTHREAD_MUTEX_RECURSIVE:
        if (owned_by_caller(m)) {
            if (m->__count == UINT_MAX) {
                return EAGAIN;
            }
            m->__count++;
            return 0;
        }
        break;
    default:
        return EINVAL;
    }
    if (__lock_timed(&m->__state, ms_until(deadline, CLOCK_REALTIME)) != 0) {
        return ETIMEDOUT;
    }
    take_ownership(m, 1);
    return 0;
}

int pthread_mutex_unlock(pthread_mutex_t *m)
{
    switch (m->__type) {
    case PTHREAD_MUTEX_NORMAL:
        __unlock(&m->__state);
        return 0;
    case PTHREAD_MUTEX_ERRORCHECK:
        if (!owned_by_caller(m)) {
            return EPERM;
        }
        break;
    case PTHREAD_MUTEX_RECURSIVE:
        if (!owned_by_caller(m)) {
            return EPERM;
        }
        if (--m->__count > 0) {
            return 0;
        }
        break;
    default:
        return EINVAL;
    }
    __atomic_store_n(&m->__owner, 0, __ATOMIC_RELAXED);
    m->__count = 0;
    __unlock(&m->__state);
    return 0;
}

int pthread_mutexattr_init(pthread_mutexattr_t *attr)
{
    attr->__type = PTHREAD_MUTEX_DEFAULT;
    return 0;
}

int pthread_mutexattr_destroy(pthread_mutexattr_t *attr)
{
    (void)attr;
    return 0;
}

int pthread_mutexattr_settype(pthread_mutexattr_t *attr, int type)
{
    if (type != PTHREAD_MUTEX_NORMAL && type != PTHREAD_MUTEX_RECURSIVE && type != PTHREAD_MUTEX_ERRORCHECK) {
        return EINVAL;
    }
    attr->__type = type;
    return 0;
}

int pthread_mutexattr_gettype(const pthread_mutexattr_t *attr, int *type)
{
    *type = attr->__type;
    return 0;
}

/* Futex words are process-local, so only PTHREAD_PROCESS_PRIVATE exists. */
int pthread_mutexattr_setpshared(pthread_mutexattr_t *attr, int shared)
{
    (void)attr;
    return shared == PTHREAD_PROCESS_PRIVATE ? 0 : (shared == PTHREAD_PROCESS_SHARED ? ENOTSUP : EINVAL);
}

int pthread_mutexattr_getpshared(const pthread_mutexattr_t *attr, int *shared)
{
    (void)attr;
    *shared = PTHREAD_PROCESS_PRIVATE;
    return 0;
}

/* Releases a mutex the caller holds for a condition wait, remembering the
 * recursion depth, and takes it back afterwards. */
static int mutex_release_for_wait(pthread_mutex_t *m, unsigned *depth)
{
    *depth = 1;
    switch (m->__type) {
    case PTHREAD_MUTEX_NORMAL:
        __unlock(&m->__state);
        return 0;
    case PTHREAD_MUTEX_ERRORCHECK:
    case PTHREAD_MUTEX_RECURSIVE:
        if (!owned_by_caller(m)) {
            return EPERM;
        }
        *depth = m->__count;
        __atomic_store_n(&m->__owner, 0, __ATOMIC_RELAXED);
        m->__count = 0;
        __unlock(&m->__state);
        return 0;
    default:
        return EINVAL;
    }
}

static void mutex_reacquire(pthread_mutex_t *m, unsigned depth)
{
    __lock(&m->__state);
    if (m->__type != PTHREAD_MUTEX_NORMAL) {
        take_ownership(m, depth);
    }
}

/* -------------------------------------------------------- condition variables */

int pthread_cond_init(pthread_cond_t *c, const pthread_condattr_t *attr)
{
    c->__sequence = 0;
    c->__waiters = 0;
    c->__clock = attr ? attr->__clock : CLOCK_REALTIME;
    return 0;
}

int pthread_cond_destroy(pthread_cond_t *c)
{
    return c->__waiters != 0 ? EBUSY : 0;
}

/*
 * A wait reads the sequence word, releases the mutex and sleeps while the word
 * is unchanged; a signal changes the word and wakes sleepers. A signal that
 * lands between the read and the sleep changes the word first, so the sleep
 * returns at once and nothing is lost. A wait may also return without a signal
 * (the standard allows it); callers re-check their predicate.
 */
static int cond_wait(pthread_cond_t *c, pthread_mutex_t *m, const struct timespec *deadline)
{
    if (deadline && bad_timespec(deadline)) {
        return EINVAL;
    }
    __atomic_fetch_add(&c->__waiters, 1, __ATOMIC_SEQ_CST);
    unsigned sequence = __atomic_load_n(&c->__sequence, __ATOMIC_SEQ_CST);
    unsigned depth;
    int result = mutex_release_for_wait(m, &depth);
    if (result != 0) {
        __atomic_fetch_sub(&c->__waiters, 1, __ATOMIC_SEQ_CST);
        return result;
    }
    long timeout = 0; /* 0 sleeps without a limit */
    if (deadline) {
        timeout = ms_until(deadline, c->__clock);
        if (timeout == 0) {
            result = ETIMEDOUT;
        }
    }
    if (result == 0 && __futex_wait(&c->__sequence, sequence, timeout) == FUTEX_TIMED_OUT) {
        result = ETIMEDOUT;
    }
    __atomic_fetch_sub(&c->__waiters, 1, __ATOMIC_SEQ_CST);
    mutex_reacquire(m, depth);
    return result;
}

int pthread_cond_wait(pthread_cond_t *restrict c, pthread_mutex_t *restrict m)
{
    return cond_wait(c, m, NULL);
}

int pthread_cond_timedwait(pthread_cond_t *restrict c, pthread_mutex_t *restrict m, const struct timespec *restrict deadline)
{
    if (bad_timespec(deadline)) {
        return EINVAL; /* also rejects a null pointer */
    }
    return cond_wait(c, m, deadline);
}

static void cond_wake(pthread_cond_t *c, long count)
{
    __atomic_fetch_add(&c->__sequence, 1, __ATOMIC_SEQ_CST);
    if (__atomic_load_n(&c->__waiters, __ATOMIC_SEQ_CST) != 0) {
        __futex_wake(&c->__sequence, count);
    }
}

int pthread_cond_signal(pthread_cond_t *c)
{
    cond_wake(c, 1);
    return 0;
}

int pthread_cond_broadcast(pthread_cond_t *c)
{
    cond_wake(c, 0);
    return 0;
}

int pthread_condattr_init(pthread_condattr_t *attr)
{
    attr->__clock = CLOCK_REALTIME;
    return 0;
}

int pthread_condattr_destroy(pthread_condattr_t *attr)
{
    (void)attr;
    return 0;
}

int pthread_condattr_setclock(pthread_condattr_t *attr, clockid_t clock)
{
    if (clock != CLOCK_REALTIME && clock != CLOCK_MONOTONIC) {
        return EINVAL;
    }
    attr->__clock = clock;
    return 0;
}

int pthread_condattr_getclock(const pthread_condattr_t *attr, clockid_t *clock)
{
    *clock = attr->__clock;
    return 0;
}

int pthread_condattr_setpshared(pthread_condattr_t *attr, int shared)
{
    (void)attr;
    return shared == PTHREAD_PROCESS_PRIVATE ? 0 : (shared == PTHREAD_PROCESS_SHARED ? ENOTSUP : EINVAL);
}

int pthread_condattr_getpshared(const pthread_condattr_t *attr, int *shared)
{
    (void)attr;
    *shared = PTHREAD_PROCESS_PRIVATE;
    return 0;
}

/* --------------------------------------------------------------------- once */

#define ONCE_RUNNING 1u
#define ONCE_DONE 2u

int pthread_once(pthread_once_t *once, void (*init)(void))
{
    for (;;) {
        unsigned state = __atomic_load_n(once, __ATOMIC_ACQUIRE);
        if (state == ONCE_DONE) {
            return 0;
        }
        if (state == 0) {
            unsigned fresh = 0;
            if (__atomic_compare_exchange_n(once, &fresh, ONCE_RUNNING, 0, __ATOMIC_ACQUIRE, __ATOMIC_RELAXED)) {
                init();
                __atomic_store_n(once, ONCE_DONE, __ATOMIC_RELEASE);
                __futex_wake(once, 0);
                return 0;
            }
            continue;
        }
        __futex_wait(once, ONCE_RUNNING, 0); /* another thread is running init */
    }
}

/* --------------------------------------------------- thread-specific data */

/* A key is an index into a table shared by the process; each thread keeps its
 * own value per key. A generation number makes a deleted key's old values
 * invisible if the index is handed out again. */
static struct {
    uint32_t generation;
    uint32_t in_use;
    void (*destructor)(void *);
} keys[PTHREAD_KEYS_MAX];
static __lock_t keys_lock;

static __thread struct {
    void *value;
    uint32_t generation;
} specific[PTHREAD_KEYS_MAX];

int pthread_key_create(pthread_key_t *key, void (*destructor)(void *))
{
    int result = EAGAIN;
    __lock(&keys_lock);
    for (unsigned i = 0; i < PTHREAD_KEYS_MAX; i++) {
        if (!keys[i].in_use) {
            keys[i].in_use = 1;
            keys[i].generation++;
            keys[i].destructor = destructor;
            *key = i;
            result = 0;
            break;
        }
    }
    __unlock(&keys_lock);
    return result;
}

int pthread_key_delete(pthread_key_t key)
{
    if (key >= PTHREAD_KEYS_MAX) {
        return EINVAL;
    }
    int result = EINVAL;
    __lock(&keys_lock);
    if (keys[key].in_use) {
        keys[key].in_use = 0;
        keys[key].generation++;
        keys[key].destructor = NULL;
        result = 0;
    }
    __unlock(&keys_lock);
    return result;
}

void *pthread_getspecific(pthread_key_t key)
{
    if (key >= PTHREAD_KEYS_MAX || !__atomic_load_n(&keys[key].in_use, __ATOMIC_ACQUIRE)) {
        return NULL;
    }
    if (specific[key].generation != __atomic_load_n(&keys[key].generation, __ATOMIC_ACQUIRE)) {
        return NULL;
    }
    return specific[key].value;
}

int pthread_setspecific(pthread_key_t key, const void *value)
{
    if (key >= PTHREAD_KEYS_MAX || !__atomic_load_n(&keys[key].in_use, __ATOMIC_ACQUIRE)) {
        return EINVAL;
    }
    specific[key].value = (void *)value;
    specific[key].generation = __atomic_load_n(&keys[key].generation, __ATOMIC_ACQUIRE);
    return 0;
}

/* Runs the destructors of the exiting thread's non-null values; a destructor
 * may store new values, so the sweep repeats a bounded number of times. */
static void run_key_destructors(void)
{
    for (int round = 0; round < PTHREAD_DESTRUCTOR_ITERATIONS; round++) {
        int ran = 0;
        for (unsigned i = 0; i < PTHREAD_KEYS_MAX; i++) {
            void *value = specific[i].value;
            if (!value || !__atomic_load_n(&keys[i].in_use, __ATOMIC_ACQUIRE) ||
                specific[i].generation != __atomic_load_n(&keys[i].generation, __ATOMIC_ACQUIRE)) {
                continue;
            }
            void (*destructor)(void *) = keys[i].destructor;
            specific[i].value = NULL;
            if (destructor) {
                destructor(value);
                ran = 1;
            }
        }
        if (!ran) {
            break;
        }
    }
}

/* --------------------------------------------------------- read-write locks */

int pthread_rwlock_init(pthread_rwlock_t *l, const pthread_rwlockattr_t *attr)
{
    (void)attr;
    pthread_mutex_init(&l->__mutex, NULL);
    pthread_cond_init(&l->__readers_may_enter, NULL);
    pthread_cond_init(&l->__writer_may_enter, NULL);
    l->__readers = l->__writer = l->__writers_waiting = 0;
    return 0;
}

int pthread_rwlock_destroy(pthread_rwlock_t *l)
{
    return l->__readers || l->__writer || l->__writers_waiting ? EBUSY : 0;
}

/* Writers are preferred: a reader waits while a writer holds the lock or is
 * queued, so a stream of readers cannot starve writers. A thread that holds a
 * read lock and asks for another while a writer waits would deadlock; POSIX
 * allows that. */
int pthread_rwlock_rdlock(pthread_rwlock_t *l)
{
    pthread_mutex_lock(&l->__mutex);
    while (l->__writer || l->__writers_waiting) {
        pthread_cond_wait(&l->__readers_may_enter, &l->__mutex);
    }
    l->__readers++;
    pthread_mutex_unlock(&l->__mutex);
    return 0;
}

int pthread_rwlock_tryrdlock(pthread_rwlock_t *l)
{
    int result = EBUSY;
    pthread_mutex_lock(&l->__mutex);
    if (!l->__writer && !l->__writers_waiting) {
        l->__readers++;
        result = 0;
    }
    pthread_mutex_unlock(&l->__mutex);
    return result;
}

int pthread_rwlock_wrlock(pthread_rwlock_t *l)
{
    pthread_mutex_lock(&l->__mutex);
    l->__writers_waiting++;
    while (l->__writer || l->__readers) {
        pthread_cond_wait(&l->__writer_may_enter, &l->__mutex);
    }
    l->__writers_waiting--;
    l->__writer = 1;
    pthread_mutex_unlock(&l->__mutex);
    return 0;
}

int pthread_rwlock_trywrlock(pthread_rwlock_t *l)
{
    int result = EBUSY;
    pthread_mutex_lock(&l->__mutex);
    if (!l->__writer && !l->__readers) {
        l->__writer = 1;
        result = 0;
    }
    pthread_mutex_unlock(&l->__mutex);
    return result;
}

int pthread_rwlock_unlock(pthread_rwlock_t *l)
{
    pthread_mutex_lock(&l->__mutex);
    if (l->__writer) {
        l->__writer = 0;
        if (l->__writers_waiting) {
            pthread_cond_signal(&l->__writer_may_enter);
        } else {
            pthread_cond_broadcast(&l->__readers_may_enter);
        }
    } else if (l->__readers > 0 && --l->__readers == 0 && l->__writers_waiting) {
        pthread_cond_signal(&l->__writer_may_enter);
    }
    pthread_mutex_unlock(&l->__mutex);
    return 0;
}

/* ----------------------------------------------------------------- barriers */

int pthread_barrier_init(pthread_barrier_t *b, const pthread_barrierattr_t *attr, unsigned count)
{
    (void)attr;
    if (count == 0) {
        return EINVAL;
    }
    pthread_mutex_init(&b->__mutex, NULL);
    pthread_cond_init(&b->__cond, NULL);
    b->__count = count;
    b->__arrived = 0;
    b->__phase = 0;
    return 0;
}

int pthread_barrier_destroy(pthread_barrier_t *b)
{
    return b->__arrived != 0 ? EBUSY : 0;
}

int pthread_barrier_wait(pthread_barrier_t *b)
{
    pthread_mutex_lock(&b->__mutex);
    if (++b->__arrived == b->__count) {
        b->__arrived = 0;
        b->__phase++;
        pthread_cond_broadcast(&b->__cond);
        pthread_mutex_unlock(&b->__mutex);
        return PTHREAD_BARRIER_SERIAL_THREAD;
    }
    unsigned phase = b->__phase;
    while (phase == b->__phase) {
        pthread_cond_wait(&b->__cond, &b->__mutex);
    }
    pthread_mutex_unlock(&b->__mutex);
    return 0;
}

/* --------------------------------------------------------------- spin locks */

int pthread_spin_init(pthread_spinlock_t *l, int shared)
{
    (void)shared;
    *l = 0;
    return 0;
}

int pthread_spin_destroy(pthread_spinlock_t *l)
{
    (void)l;
    return 0;
}

int pthread_spin_trylock(pthread_spinlock_t *l)
{
    int expected = 0;
    return __atomic_compare_exchange_n(l, &expected, 1, 0, __ATOMIC_ACQUIRE, __ATOMIC_RELAXED) ? 0 : EBUSY;
}

/* With one CPU a spinning thread only delays the holder, so every failure
 * yields instead of looping. */
int pthread_spin_lock(pthread_spinlock_t *l)
{
    while (pthread_spin_trylock(l) != 0) {
        sched_yield();
    }
    return 0;
}

int pthread_spin_unlock(pthread_spinlock_t *l)
{
    __atomic_store_n(l, 0, __ATOMIC_RELEASE);
    return 0;
}
