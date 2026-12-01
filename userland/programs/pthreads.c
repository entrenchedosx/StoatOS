/*
 * POSIX threads on StoatOS: creation, joining, detaching and slot recycling,
 * every synchronisation primitive, and the thread safety of the allocator,
 * stdio and the thread-local library state. Threads share one CPU and are
 * preempted by a timer, so the tests give up the CPU in the middle of critical
 * sections (sched_yield) to force the interleavings that expose a missing lock.
 *
 * A failed check ends the process with status 1 and a message on the console,
 * which the runner reports. A watchdog thread ends a hung test with status 3.
 */
// stoat-stack: 128
#include "check.h"
#include <fcntl.h>
#include <limits.h>
#include <pthread.h>
#include <sched.h>
#include <semaphore.h>
#include <stdint.h>
#include <sys/stat.h>
#include <stoat/stoat.h>
#include <time.h>
#include <unistd.h>
#include <wchar.h>

#define DIR_PATH "/home/stoat/ctest"
#define WATCHDOG_SECONDS 240
/* A process has 64 threads in all: main, the watchdog and 62 more. */
#define FREE_THREADS 62

static const char *current_test = "start";
static volatile int finished;

static void *watchdog(void *unused)
{
    (void)unused;
    for (int i = 0; i < WATCHDOG_SECONDS && !finished; i++) {
        sleep(1);
    }
    if (!finished) {
        fprintf(stderr, "pthreads: watchdog: test '%s' is still running after %d s\n", current_test, WATCHDOG_SECONDS);
        _exit(3);
    }
    return NULL;
}

static long mono_ms(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (long)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

static struct timespec after_ms(clockid_t clock, long ms)
{
    struct timespec t;
    clock_gettime(clock, &t);
    long long ns = t.tv_nsec + (long long)ms * 1000000;
    long long seconds = ns / 1000000000;
    ns %= 1000000000;
    if (ns < 0) { /* a deadline in the past: keep tv_nsec in range */
        ns += 1000000000;
        seconds--;
    }
    t.tv_sec += (time_t)seconds;
    t.tv_nsec = (long)ns;
    return t;
}

/* Polls until the condition holds; a condition that never does fails the test. */
#define WAIT_UNTIL(condition)                         \
    do {                                              \
        long started_ = mono_ms();                    \
        while (!(condition)) {                        \
            CHECK(mono_ms() - started_ < 10000);      \
            usleep(1000);                             \
        }                                             \
    } while (0)

#define ADD(variable, amount) __atomic_add_fetch(&(variable), (amount), __ATOMIC_SEQ_CST)

/* ------------------------------------------------------- create and join */

static void *return_square(void *argument)
{
    long n = (long)argument;
    errno = 1000 + (int)n;
    usleep(2000);
    sched_yield();
    CHECK(errno == 1000 + (int)n); /* errno belongs to the thread */
    return (void *)(n * n + 1);
}

static void *report_self(void *argument)
{
    *(pthread_t *)argument = pthread_self();
    CHECK(pthread_join(pthread_self(), NULL) == EDEADLK);
    return NULL;
}

static void test_create_join(void)
{
    pthread_t threads[8];
    errno = 7;
    for (long i = 0; i < 8; i++) {
        CHECK(pthread_create(&threads[i], NULL, return_square, (void *)i) == 0);
    }
    for (long i = 0; i < 8; i++) {
        void *result = NULL;
        CHECK(pthread_join(threads[i], &result) == 0);
        CHECK((long)result == i * i + 1);
    }
    CHECK(errno == 7); /* the other threads' errno values did not leak into this one */

    pthread_t inside, outside;
    CHECK(pthread_create(&outside, NULL, report_self, &inside) == 0);
    CHECK(pthread_join(outside, NULL) == 0);
    CHECK(pthread_equal(inside, outside) && !pthread_equal(inside, pthread_self()));
    CHECK(pthread_join(pthread_self(), NULL) == EDEADLK);
    CHECK(pthread_create(&outside, NULL, NULL, NULL) == EINVAL);
    printf("pthreads: create/join: 8 results returned, errno private to each thread, self-join refused\n");
}

static void *exit_with_value(void *argument)
{
    pthread_exit((void *)((long)argument + 70)); /* never returns */
}

static void test_pthread_exit(void)
{
    pthread_t t;
    void *result = NULL;
    CHECK(pthread_create(&t, NULL, exit_with_value, (void *)7) == 0);
    CHECK(pthread_join(t, &result) == 0 && (long)result == 77);
    printf("pthreads: pthread_exit delivers its value to pthread_join\n");
}

/* --------------------------------------------------- limits and recycling */

static sem_t gate;

static void *wait_at_gate(void *argument)
{
    CHECK(sem_wait(&gate) == 0);
    return argument;
}

static void test_thread_limit_and_recycling(void)
{
    for (int round = 0; round < 3; round++) {
        pthread_t t[64];
        int created = 0;
        for (; created < 64; created++) {
            int rc = pthread_create(&t[created], NULL, wait_at_gate, (void *)(long)created);
            if (rc != 0) {
                CHECK(rc == EAGAIN); /* the kernel refuses a 65th thread */
                break;
            }
        }
        CHECK(created == FREE_THREADS);
        for (int i = 0; i < created; i++) {
            CHECK(sem_post(&gate) == 0);
        }
        for (int i = 0; i < created; i++) {
            void *result = NULL;
            CHECK(pthread_join(t[i], &result) == 0 && (long)result == i);
        }
    }
    printf("pthreads: limit: %d threads at once, then EAGAIN; all slots reused in 3 rounds\n", FREE_THREADS);
}

static int detached_done;

static void *detached_worker(void *argument)
{
    (void)argument;
    usleep(500);
    ADD(detached_done, 1);
    return NULL;
}

static void test_detached_threads(void)
{
    pthread_attr_t attr;
    CHECK(pthread_attr_init(&attr) == 0 && pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED) == 0);
    int state = -1;
    CHECK(pthread_attr_getdetachstate(&attr, &state) == 0 && state == PTHREAD_CREATE_DETACHED);
    CHECK(pthread_attr_setdetachstate(&attr, 99) == EINVAL);
    /* Nine waves of nine: 81 threads through 62 kernel slots, so the slots of
     * finished detached threads must be recycled for the later waves to start. */
    for (int wave = 1; wave <= 9; wave++) {
        for (int i = 0; i < 9; i++) {
            pthread_t t;
            CHECK(pthread_create(&t, &attr, detached_worker, NULL) == 0);
        }
        WAIT_UNTIL(__atomic_load_n(&detached_done, __ATOMIC_SEQ_CST) == wave * 9);
    }
    CHECK(pthread_attr_destroy(&attr) == 0);

    /* pthread_detach on a thread that is still running, and on one that has
     * already finished. */
    pthread_t running;
    CHECK(pthread_create(&running, NULL, wait_at_gate, NULL) == 0);
    CHECK(pthread_detach(running) == 0);
    CHECK(sem_post(&gate) == 0);
    pthread_t finished_thread;
    int before = detached_done;
    CHECK(pthread_create(&finished_thread, NULL, detached_worker, NULL) == 0);
    WAIT_UNTIL(__atomic_load_n(&detached_done, __ATOMIC_SEQ_CST) == before + 1);
    usleep(20000); /* let it reach its exit */
    CHECK(pthread_detach(finished_thread) == 0);
    printf("pthreads: detached: 81 detached threads ran through 62 slots; detach works before and after the exit\n");
}

/* ----------------------------------------------------------------- mutexes */

static pthread_mutex_t counter_lock = PTHREAD_MUTEX_INITIALIZER;
static long counter;
#define INCREMENTS 3000

/* The CPU is given up between the read and the write, which loses updates
 * unless the lock keeps the other threads out. */
static void *increment_locked(void *argument)
{
    (void)argument;
    for (int i = 0; i < INCREMENTS; i++) {
        CHECK(pthread_mutex_lock(&counter_lock) == 0);
        long value = counter;
        if (i % 50 == 0) {
            sched_yield();
        }
        counter = value + 1;
        CHECK(pthread_mutex_unlock(&counter_lock) == 0);
    }
    return NULL;
}

static void *increment_unlocked(void *argument)
{
    (void)argument;
    for (int i = 0; i < INCREMENTS; i++) {
        long value = *(volatile long *)&counter;
        if (i % 50 == 0) {
            sched_yield();
        }
        *(volatile long *)&counter = value + 1;
    }
    return NULL;
}

static void run_four(void *(*entry)(void *))
{
    pthread_t t[4];
    for (int i = 0; i < 4; i++) {
        CHECK(pthread_create(&t[i], NULL, entry, NULL) == 0);
    }
    for (int i = 0; i < 4; i++) {
        CHECK(pthread_join(t[i], NULL) == 0);
    }
}

static void test_mutex_exclusion(void)
{
    counter = 0;
    run_four(increment_locked);
    CHECK(counter == 4 * INCREMENTS);
    /* The control: without the lock the same loop loses updates, so the test
     * above can tell a working lock from a missing one. */
    counter = 0;
    run_four(increment_unlocked);
    CHECK(counter < 4 * INCREMENTS);
    printf("pthreads: mutex: %d locked increments exact; the unlocked control lost %ld of them\n", 4 * INCREMENTS,
           4 * INCREMENTS - counter);
}

static pthread_mutex_t shared_mutex;
static int thread_result;

static void *unlock_foreign_mutex(void *argument)
{
    (void)argument;
    thread_result = pthread_mutex_unlock(&shared_mutex);
    return NULL;
}

static void *timed_lock_attempt(void *argument)
{
    long wait = (long)argument;
    struct timespec deadline = after_ms(CLOCK_REALTIME, wait);
    long started = mono_ms();
    thread_result = pthread_mutex_timedlock(&shared_mutex, &deadline);
    thread_result |= (int)((mono_ms() - started) << 16); /* the elapsed time rides in the upper bits */
    if ((thread_result & 0xffff) == 0) {
        pthread_mutex_unlock(&shared_mutex);
    }
    return NULL;
}

static void test_mutex_types(void)
{
    pthread_mutexattr_t attr;
    pthread_mutex_t m;
    int type = -1;
    CHECK(pthread_mutexattr_init(&attr) == 0);
    CHECK(pthread_mutexattr_gettype(&attr, &type) == 0 && type == PTHREAD_MUTEX_DEFAULT);
    CHECK(pthread_mutexattr_settype(&attr, 77) == EINVAL);
    CHECK(pthread_mutexattr_setpshared(&attr, PTHREAD_PROCESS_SHARED) == ENOTSUP);
    CHECK(pthread_mutexattr_setpshared(&attr, PTHREAD_PROCESS_PRIVATE) == 0);

    /* Normal: trylock reports a held mutex; a held mutex cannot be destroyed. */
    CHECK(pthread_mutex_init(&m, NULL) == 0);
    CHECK(pthread_mutex_trylock(&m) == 0 && pthread_mutex_trylock(&m) == EBUSY);
    CHECK(pthread_mutex_destroy(&m) == EBUSY);
    CHECK(pthread_mutex_unlock(&m) == 0 && pthread_mutex_destroy(&m) == 0);

    /* Error-checking: relocking and foreign or surplus unlocks are errors. */
    CHECK(pthread_mutexattr_settype(&attr, PTHREAD_MUTEX_ERRORCHECK) == 0 && pthread_mutex_init(&shared_mutex, &attr) == 0);
    CHECK(pthread_mutex_lock(&shared_mutex) == 0);
    CHECK(pthread_mutex_lock(&shared_mutex) == EDEADLK);
    CHECK(pthread_mutex_trylock(&shared_mutex) == EBUSY);
    pthread_t t;
    CHECK(pthread_create(&t, NULL, unlock_foreign_mutex, NULL) == 0 && pthread_join(t, NULL) == 0);
    CHECK(thread_result == EPERM); /* another thread may not unlock it */
    CHECK(pthread_mutex_unlock(&shared_mutex) == 0);
    CHECK(pthread_mutex_unlock(&shared_mutex) == EPERM);

    /* Recursive: three locks need three unlocks. */
    CHECK(pthread_mutexattr_settype(&attr, PTHREAD_MUTEX_RECURSIVE) == 0 && pthread_mutex_init(&m, &attr) == 0);
    for (int i = 0; i < 3; i++) {
        CHECK(pthread_mutex_lock(&m) == 0);
    }
    CHECK(pthread_mutex_trylock(&m) == 0);
    for (int i = 0; i < 4; i++) {
        CHECK(pthread_mutex_unlock(&m) == 0);
    }
    CHECK(pthread_mutex_unlock(&m) == EPERM);
    pthread_mutex_t recursive = PTHREAD_RECURSIVE_MUTEX_INITIALIZER_NP;
    CHECK(pthread_mutex_lock(&recursive) == 0 && pthread_mutex_lock(&recursive) == 0);
    CHECK(pthread_mutex_unlock(&recursive) == 0 && pthread_mutex_unlock(&recursive) == 0);

    /* A timed lock on a mutex another thread holds times out, then succeeds
     * once it is free. */
    CHECK(pthread_mutex_init(&shared_mutex, NULL) == 0 && pthread_mutex_lock(&shared_mutex) == 0);
    CHECK(pthread_create(&t, NULL, timed_lock_attempt, (void *)60L) == 0 && pthread_join(t, NULL) == 0);
    CHECK((thread_result & 0xffff) == ETIMEDOUT);
    long waited = thread_result >> 16;
    CHECK(waited >= 40 && waited < 5000);
    CHECK(pthread_mutex_unlock(&shared_mutex) == 0);
    CHECK(pthread_create(&t, NULL, timed_lock_attempt, (void *)60L) == 0 && pthread_join(t, NULL) == 0);
    CHECK((thread_result & 0xffff) == 0);
    struct timespec bad = {0, 2000000000L};
    CHECK(pthread_mutex_timedlock(&shared_mutex, &bad) == EINVAL);
    printf("pthreads: mutex types: errorcheck, recursive, timedlock (gave up after %ld ms of 60) behave as specified\n", waited);
}

/* ------------------------------------------------------ condition variables */

#define QUEUE_CAPACITY 4
#define PER_PRODUCER 400

static struct {
    int items[QUEUE_CAPACITY];
    int head, count;
    pthread_mutex_t lock;
    pthread_cond_t not_full, not_empty;
} queue = {.lock = PTHREAD_MUTEX_INITIALIZER, .not_full = PTHREAD_COND_INITIALIZER, .not_empty = PTHREAD_COND_INITIALIZER};

static void queue_put(int item)
{
    pthread_mutex_lock(&queue.lock);
    while (queue.count == QUEUE_CAPACITY) {
        pthread_cond_wait(&queue.not_full, &queue.lock);
    }
    queue.items[(queue.head + queue.count++) % QUEUE_CAPACITY] = item;
    pthread_cond_signal(&queue.not_empty);
    pthread_mutex_unlock(&queue.lock);
}

static int queue_take(void)
{
    pthread_mutex_lock(&queue.lock);
    while (queue.count == 0) {
        pthread_cond_wait(&queue.not_empty, &queue.lock);
    }
    int item = queue.items[queue.head];
    queue.head = (queue.head + 1) % QUEUE_CAPACITY;
    queue.count--;
    pthread_cond_signal(&queue.not_full);
    pthread_mutex_unlock(&queue.lock);
    return item;
}

static void *producer(void *argument)
{
    long id = (long)argument;
    for (int i = 0; i < PER_PRODUCER; i++) {
        queue_put((int)(id << 16) | i);
    }
    return NULL;
}

static long consumed_total[2];

static void *consumer(void *argument)
{
    long slot = (long)argument;
    int last[2] = {-1, -1};
    for (;;) {
        int item = queue_take();
        if (item < 0) {
            return NULL;
        }
        int from = item >> 16, sequence = item & 0xffff;
        CHECK(from < 2 && sequence > last[from]); /* one producer's items arrive in order */
        last[from] = sequence;
        consumed_total[slot] += sequence + 1;
    }
}

static void test_condvar_queue(void)
{
    pthread_t p[2], c[2];
    for (long i = 0; i < 2; i++) {
        CHECK(pthread_create(&p[i], NULL, producer, (void *)i) == 0);
        CHECK(pthread_create(&c[i], NULL, consumer, (void *)i) == 0);
    }
    for (int i = 0; i < 2; i++) {
        CHECK(pthread_join(p[i], NULL) == 0);
    }
    queue_put(-1);
    queue_put(-1);
    for (int i = 0; i < 2; i++) {
        CHECK(pthread_join(c[i], NULL) == 0);
    }
    long expected = 2L * PER_PRODUCER * (PER_PRODUCER + 1) / 2;
    CHECK(consumed_total[0] + consumed_total[1] == expected);
    CHECK(queue.count == 0);
    printf("pthreads: condvar: %d items through a %d-slot queue, two producers and two consumers, none lost\n", 2 * PER_PRODUCER,
           QUEUE_CAPACITY);
}

static pthread_mutex_t gate_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t gate_cond = PTHREAD_COND_INITIALIZER;
static int sleepers, released, tickets, taken;

static void *wait_for_release(void *argument)
{
    (void)argument;
    pthread_mutex_lock(&gate_lock);
    sleepers++;
    while (!released) {
        pthread_cond_wait(&gate_cond, &gate_lock);
    }
    taken++;
    pthread_mutex_unlock(&gate_lock);
    return NULL;
}

static void *wait_for_ticket(void *argument)
{
    (void)argument;
    pthread_mutex_lock(&gate_lock);
    sleepers++;
    while (tickets == 0) {
        pthread_cond_wait(&gate_cond, &gate_lock);
    }
    tickets--;
    taken++;
    pthread_mutex_unlock(&gate_lock);
    return NULL;
}

static int read_locked(int *variable)
{
    pthread_mutex_lock(&gate_lock);
    int value = *variable;
    pthread_mutex_unlock(&gate_lock);
    return value;
}

static void test_condvar_broadcast_and_signal(void)
{
    pthread_t t[6];
    sleepers = released = taken = 0;
    for (int i = 0; i < 6; i++) {
        CHECK(pthread_create(&t[i], NULL, wait_for_release, NULL) == 0);
    }
    WAIT_UNTIL(read_locked(&sleepers) == 6);
    usleep(10000); /* all six are inside pthread_cond_wait */
    CHECK(read_locked(&taken) == 0);
    pthread_mutex_lock(&gate_lock);
    released = 1;
    pthread_cond_broadcast(&gate_cond);
    pthread_mutex_unlock(&gate_lock);
    for (int i = 0; i < 6; i++) {
        CHECK(pthread_join(t[i], NULL) == 0);
    }
    CHECK(taken == 6);

    /* One signal releases one waiter. */
    sleepers = taken = tickets = 0;
    for (int i = 0; i < 3; i++) {
        CHECK(pthread_create(&t[i], NULL, wait_for_ticket, NULL) == 0);
    }
    WAIT_UNTIL(read_locked(&sleepers) == 3);
    usleep(10000);
    for (int step = 1; step <= 3; step++) {
        pthread_mutex_lock(&gate_lock);
        tickets++;
        pthread_cond_signal(&gate_cond);
        pthread_mutex_unlock(&gate_lock);
        WAIT_UNTIL(read_locked(&taken) == step);
        usleep(20000);
        CHECK(read_locked(&taken) == step); /* the signal did not wake a second waiter for good */
    }
    for (int i = 0; i < 3; i++) {
        CHECK(pthread_join(t[i], NULL) == 0);
    }
    printf("pthreads: condvar: one broadcast released 6 waiters; three signals released 3, one each\n");
}

static void test_condvar_timeouts(void)
{
    pthread_condattr_t attr;
    pthread_cond_t cond;
    pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
    clockid_t clock = -1;
    CHECK(pthread_condattr_init(&attr) == 0 && pthread_condattr_setclock(&attr, CLOCK_MONOTONIC) == 0);
    CHECK(pthread_condattr_getclock(&attr, &clock) == 0 && clock == CLOCK_MONOTONIC);
    CHECK(pthread_condattr_setclock(&attr, 99) == EINVAL);
    CHECK(pthread_cond_init(&cond, &attr) == 0);

    CHECK(pthread_mutex_lock(&lock) == 0);
    struct timespec deadline = after_ms(CLOCK_MONOTONIC, 60);
    long started = mono_ms();
    CHECK(pthread_cond_timedwait(&cond, &lock, &deadline) == ETIMEDOUT);
    long waited = mono_ms() - started;
    CHECK(waited >= 40 && waited < 5000);
    CHECK(pthread_mutex_trylock(&lock) == EBUSY); /* the mutex is held again after the timeout */

    deadline = after_ms(CLOCK_MONOTONIC, -100); /* already passed */
    started = mono_ms();
    CHECK(pthread_cond_timedwait(&cond, &lock, &deadline) == ETIMEDOUT);
    CHECK(mono_ms() - started < 40);
    struct timespec bad = {0, -1};
    CHECK(pthread_cond_timedwait(&cond, &lock, &bad) == EINVAL);
    CHECK(pthread_cond_timedwait(&cond, &lock, NULL) == EINVAL);
    CHECK(pthread_mutex_unlock(&lock) == 0);
    CHECK(pthread_cond_destroy(&cond) == 0);
    printf("pthreads: condvar: a 60 ms timed wait gave up after %ld ms with the mutex held again\n", waited);
}

/* ------------------------------------------------------- once, keys, locks */

static pthread_once_t once_control = PTHREAD_ONCE_INIT;
static int once_runs, once_value;

static void once_init(void)
{
    usleep(20000); /* long enough for the others to arrive while it runs */
    once_runs++;
    once_value = 42;
}

static void *once_user(void *argument)
{
    (void)argument;
    CHECK(pthread_once(&once_control, once_init) == 0);
    CHECK(once_value == 42); /* nobody returns before the initialiser has finished */
    return NULL;
}

static void test_once(void)
{
    pthread_t t[8];
    for (int i = 0; i < 8; i++) {
        CHECK(pthread_create(&t[i], NULL, once_user, NULL) == 0);
    }
    for (int i = 0; i < 8; i++) {
        CHECK(pthread_join(t[i], NULL) == 0);
    }
    CHECK(pthread_once(&once_control, once_init) == 0);
    CHECK(once_runs == 1);
    printf("pthreads: once: the initialiser ran exactly once for 8 racing threads\n");
}

static pthread_key_t key;
static int destructor_calls;
static long destructor_sum;

static void count_destructor(void *value)
{
    ADD(destructor_calls, 1);
    ADD(destructor_sum, (long)value);
}

static void *key_user(void *argument)
{
    long id = (long)argument;
    CHECK(pthread_getspecific(key) == NULL); /* every thread starts with no value */
    CHECK(pthread_setspecific(key, (void *)(100 + id)) == 0);
    usleep(1000 * (id + 1));
    sched_yield();
    CHECK(pthread_getspecific(key) == (void *)(100 + id)); /* and keeps its own */
    return NULL;
}

static int rearmed;

static void rearming_destructor(void *value)
{
    rearmed++;
    pthread_setspecific(key, value); /* store again: the destructor sweep repeats, but only a bounded number of times */
}

static void *rearming_user(void *argument)
{
    return (void *)(long)pthread_setspecific(key, argument);
}

static void test_keys(void)
{
    CHECK(pthread_key_create(&key, count_destructor) == 0);
    pthread_t t[4];
    for (long i = 0; i < 4; i++) {
        CHECK(pthread_create(&t[i], NULL, key_user, (void *)i) == 0);
    }
    for (int i = 0; i < 4; i++) {
        CHECK(pthread_join(t[i], NULL) == 0);
    }
    CHECK(destructor_calls == 4 && destructor_sum == 100 + 101 + 102 + 103); /* one call per thread, with its value */
    CHECK(pthread_getspecific(key) == NULL); /* this thread never set one */

    /* A deleted key's index may be reused; the old value must not reappear. */
    CHECK(pthread_setspecific(key, (void *)5) == 0 && pthread_getspecific(key) == (void *)5);
    CHECK(pthread_key_delete(key) == 0);
    CHECK(pthread_getspecific(key) == NULL && pthread_setspecific(key, (void *)1) == EINVAL);
    CHECK(pthread_key_delete(key) == EINVAL);
    pthread_key_t second;
    CHECK(pthread_key_create(&second, NULL) == 0);
    CHECK(pthread_getspecific(second) == NULL);
    CHECK(pthread_key_delete(second) == 0);

    /* A destructor that stores a new value runs at most PTHREAD_DESTRUCTOR_ITERATIONS times. */
    CHECK(pthread_key_create(&key, rearming_destructor) == 0);
    pthread_t r;
    CHECK(pthread_create(&r, NULL, rearming_user, (void *)9) == 0 && pthread_join(r, NULL) == 0);
    CHECK(rearmed == PTHREAD_DESTRUCTOR_ITERATIONS);
    CHECK(pthread_key_delete(key) == 0);

    /* The table is finite. */
    pthread_key_t all[PTHREAD_KEYS_MAX];
    int made = 0;
    while (made < PTHREAD_KEYS_MAX && pthread_key_create(&all[made], NULL) == 0) {
        made++;
    }
    CHECK(made == PTHREAD_KEYS_MAX);
    pthread_key_t extra;
    CHECK(pthread_key_create(&extra, NULL) == EAGAIN);
    for (int i = 0; i < made; i++) {
        CHECK(pthread_key_delete(all[i]) == 0);
    }
    printf("pthreads: keys: private values, destructors at thread exit, bounded re-arming, %d keys, reuse is clean\n", PTHREAD_KEYS_MAX);
}

static pthread_rwlock_t rwlock = PTHREAD_RWLOCK_INITIALIZER;
static int shared_a, shared_b, readers_inside, writers_inside, most_readers;

static void *rw_reader(void *argument)
{
    (void)argument;
    for (int i = 0; i < 300; i++) {
        CHECK(pthread_rwlock_rdlock(&rwlock) == 0);
        int inside = ADD(readers_inside, 1);
        if (inside > most_readers) {
            most_readers = inside;
        }
        CHECK(__atomic_load_n(&writers_inside, __ATOMIC_SEQ_CST) == 0);
        int a = shared_a;
        if (i % 3 == 0) {
            sched_yield();
        }
        CHECK(a == shared_b); /* a writer never leaves the pair half updated where a reader can see it */
        ADD(readers_inside, -1);
        CHECK(pthread_rwlock_unlock(&rwlock) == 0);
    }
    return NULL;
}

static void *rw_writer(void *argument)
{
    (void)argument;
    for (int i = 0; i < 100; i++) {
        CHECK(pthread_rwlock_wrlock(&rwlock) == 0);
        CHECK(ADD(writers_inside, 1) == 1 && __atomic_load_n(&readers_inside, __ATOMIC_SEQ_CST) == 0);
        shared_a++;
        sched_yield();
        shared_b++;
        ADD(writers_inside, -1);
        CHECK(pthread_rwlock_unlock(&rwlock) == 0);
    }
    return NULL;
}

static void test_rwlock(void)
{
    CHECK(pthread_rwlock_wrlock(&rwlock) == 0);
    CHECK(pthread_rwlock_tryrdlock(&rwlock) == EBUSY && pthread_rwlock_trywrlock(&rwlock) == EBUSY);
    CHECK(pthread_rwlock_unlock(&rwlock) == 0);
    CHECK(pthread_rwlock_rdlock(&rwlock) == 0 && pthread_rwlock_tryrdlock(&rwlock) == 0);
    CHECK(pthread_rwlock_trywrlock(&rwlock) == EBUSY);
    CHECK(pthread_rwlock_unlock(&rwlock) == 0 && pthread_rwlock_unlock(&rwlock) == 0);

    pthread_t t[5];
    for (long i = 0; i < 3; i++) {
        CHECK(pthread_create(&t[i], NULL, rw_reader, NULL) == 0);
    }
    for (long i = 3; i < 5; i++) {
        CHECK(pthread_create(&t[i], NULL, rw_writer, NULL) == 0);
    }
    for (int i = 0; i < 5; i++) {
        CHECK(pthread_join(t[i], NULL) == 0);
    }
    CHECK(shared_a == 200 && shared_b == 200);
    CHECK(most_readers >= 2); /* readers really did share the lock */
    CHECK(pthread_rwlock_destroy(&rwlock) == 0);
    printf("pthreads: rwlock: 3 readers and 2 writers; writers exclusive, up to %d readers together\n", most_readers);
}

#define BARRIER_THREADS 5
#define PHASES 25
static pthread_barrier_t barrier;
static int arrivals, serial_threads;

static void *barrier_user(void *argument)
{
    (void)argument;
    for (int phase = 0; phase < PHASES; phase++) {
        ADD(arrivals, 1);
        int rc = pthread_barrier_wait(&barrier);
        CHECK(rc == 0 || rc == PTHREAD_BARRIER_SERIAL_THREAD);
        if (rc == PTHREAD_BARRIER_SERIAL_THREAD) {
            ADD(serial_threads, 1);
        }
        int seen = __atomic_load_n(&arrivals, __ATOMIC_SEQ_CST);
        /* Nobody passes before all have arrived, and nobody is a whole phase ahead. */
        CHECK(seen >= (phase + 1) * BARRIER_THREADS && seen <= (phase + 2) * BARRIER_THREADS);
        if (phase % 5 == 0) {
            sched_yield();
        }
    }
    return NULL;
}

static void test_barrier(void)
{
    CHECK(pthread_barrier_init(&barrier, NULL, 0) == EINVAL);
    CHECK(pthread_barrier_init(&barrier, NULL, BARRIER_THREADS) == 0);
    pthread_t t[BARRIER_THREADS];
    for (int i = 0; i < BARRIER_THREADS; i++) {
        CHECK(pthread_create(&t[i], NULL, barrier_user, NULL) == 0);
    }
    for (int i = 0; i < BARRIER_THREADS; i++) {
        CHECK(pthread_join(t[i], NULL) == 0);
    }
    CHECK(serial_threads == PHASES); /* exactly one thread per phase gets the serial result */
    CHECK(pthread_barrier_destroy(&barrier) == 0);
    printf("pthreads: barrier: %d threads through %d phases, one serial thread per phase\n", BARRIER_THREADS, PHASES);
}

static pthread_spinlock_t spin;
static long spin_counter;

static void *spin_user(void *argument)
{
    (void)argument;
    for (int i = 0; i < 1500; i++) {
        CHECK(pthread_spin_lock(&spin) == 0);
        long value = spin_counter;
        if (i % 100 == 0) {
            sched_yield();
        }
        spin_counter = value + 1;
        CHECK(pthread_spin_unlock(&spin) == 0);
    }
    return NULL;
}

static void test_spinlock(void)
{
    CHECK(pthread_spin_init(&spin, 0) == 0);
    CHECK(pthread_spin_trylock(&spin) == 0 && pthread_spin_trylock(&spin) == EBUSY && pthread_spin_unlock(&spin) == 0);
    run_four(spin_user);
    CHECK(spin_counter == 4 * 1500);
    CHECK(pthread_spin_destroy(&spin) == 0);
    printf("pthreads: spinlock: 6000 increments from 4 threads, none lost\n");
}

/* -------------------------------------------------------------- semaphores */

static sem_t items, space;
static int consumed_items;

static void *sem_producer(void *argument)
{
    (void)argument;
    for (int i = 0; i < 100; i++) {
        CHECK(sem_wait(&space) == 0);
        CHECK(sem_post(&items) == 0);
        if (i % 10 == 0) {
            sched_yield();
        }
    }
    return NULL;
}

static void *sem_consumer(void *argument)
{
    (void)argument;
    for (int i = 0; i < 100; i++) {
        CHECK(sem_wait(&items) == 0);
        ADD(consumed_items, 1);
        CHECK(sem_post(&space) == 0);
    }
    return NULL;
}

static void test_semaphores(void)
{
    sem_t s;
    CHECK(sem_init(&s, 0, 0) == 0);
    CHECK_FAILS(sem_trywait(&s), EAGAIN);
    CHECK(sem_post(&s) == 0);
    int value = -1;
    CHECK(sem_getvalue(&s, &value) == 0 && value == 1);
    CHECK(sem_trywait(&s) == 0);
    struct timespec deadline = after_ms(CLOCK_REALTIME, 50);
    long started = mono_ms();
    CHECK_FAILS(sem_timedwait(&s, &deadline), ETIMEDOUT);
    long waited = mono_ms() - started;
    CHECK(waited >= 35 && waited < 5000);
    struct timespec bad = {0, 1000000000L};
    CHECK_FAILS(sem_timedwait(&s, &bad), EINVAL);
    CHECK_FAILS(sem_init(&s, 1, 0), ENOSYS);
    CHECK(sem_init(&s, 0, SEM_VALUE_MAX) == 0);
    CHECK_FAILS(sem_post(&s), EOVERFLOW);
    CHECK(sem_destroy(&s) == 0);

    /* Three producers and three consumers share a 5-slot buffer built from two semaphores. */
    CHECK(sem_init(&items, 0, 0) == 0 && sem_init(&space, 0, 5) == 0);
    pthread_t t[6];
    for (int i = 0; i < 3; i++) {
        CHECK(pthread_create(&t[i], NULL, sem_producer, NULL) == 0);
        CHECK(pthread_create(&t[3 + i], NULL, sem_consumer, NULL) == 0);
    }
    for (int i = 0; i < 6; i++) {
        CHECK(pthread_join(t[i], NULL) == 0);
    }
    CHECK(consumed_items == 300);
    CHECK(sem_getvalue(&items, &value) == 0 && value == 0);
    CHECK(sem_getvalue(&space, &value) == 0 && value == 5);
    printf("pthreads: semaphores: 300 items through 3+3 threads; a 50 ms timed wait gave up after %ld ms\n", waited);
}

/* --------------------------------------------- thread safety of the library */

static void *malloc_worker(void *argument)
{
    long id = (long)argument;
    unsigned seed = 7919u + (unsigned)id;
    void *block[16] = {0};
    size_t length[16] = {0};
    unsigned char pattern[16] = {0};
    for (int i = 0; i < 2500; i++) {
        int s = (int)(rand_r(&seed) % 16);
        if (block[s]) {
            unsigned char *p = block[s];
            for (size_t k = 0; k < length[s]; k += 17) {
                CHECK(p[k] == pattern[s]); /* nobody else wrote into this block */
            }
            CHECK(p[length[s] - 1] == pattern[s]);
            free(block[s]);
            block[s] = NULL;
            continue;
        }
        size_t n = 1 + rand_r(&seed) % 3000;
        if (i % 211 == 0) {
            n = 150000 + rand_r(&seed) % 60000; /* a mapped block now and then */
        }
        unsigned char *p = malloc(n);
        CHECK(p != NULL);
        pattern[s] = (unsigned char)(id * 37 + i);
        memset(p, pattern[s], n);
        if (i % 5 == 0) { /* growing keeps the old bytes */
            size_t bigger = n + 1 + rand_r(&seed) % 2000;
            unsigned char *q = realloc(p, bigger);
            CHECK(q != NULL);
            for (size_t k = 0; k < n; k += 13) {
                CHECK(q[k] == pattern[s]);
            }
            memset(q, pattern[s], bigger);
            p = q;
            n = bigger;
        }
        block[s] = p;
        length[s] = n;
        if (i % 64 == 0) {
            sched_yield();
        }
    }
    for (int s = 0; s < 16; s++) {
        free(block[s]);
    }
    return NULL;
}

static void test_malloc(void)
{
    struct stoat_heap_stats before, after;
    stoat_heap_stats(&before);
    pthread_t t[4];
    for (long i = 0; i < 4; i++) {
        CHECK(pthread_create(&t[i], NULL, malloc_worker, (void *)i) == 0);
    }
    for (int i = 0; i < 4; i++) {
        CHECK(pthread_join(t[i], NULL) == 0);
    }
    stoat_heap_stats(&after);
    CHECK(after.live_bytes == before.live_bytes); /* every block came back, the heap books balance */
    printf("pthreads: malloc: 4 threads, 10000 allocations with growth and large blocks, no corruption, live bytes %zu = %zu\n",
           before.live_bytes, after.live_bytes);
}

static FILE *shared_stream;

static void *line_writer(void *argument)
{
    long id = (long)argument;
    for (int i = 0; i < 250; i++) {
        fprintf(shared_stream, "T%ld line %04d %.*s\n", id, i, 10 + i % 50, "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz0123456789");
        if (i % 25 == 0) {
            flockfile(shared_stream); /* three lines that must stay together */
            fprintf(shared_stream, "T%ld group %04d a\n", id, i);
            sched_yield();
            fprintf(shared_stream, "T%ld group %04d b\n", id, i);
            fputs("tail\n", shared_stream);
            funlockfile(shared_stream);
        }
    }
    return NULL;
}

static void test_stdio_shared_file(void)
{
    mkdir(DIR_PATH, 0755);
    const char *path = DIR_PATH "/pthreads-lines.txt";
    shared_stream = fopen(path, "w");
    CHECK(shared_stream != NULL);
    pthread_t t[4];
    for (long i = 0; i < 4; i++) {
        CHECK(pthread_create(&t[i], NULL, line_writer, (void *)i) == 0);
    }
    for (int i = 0; i < 4; i++) {
        CHECK(pthread_join(t[i], NULL) == 0);
    }
    CHECK(fclose(shared_stream) == 0);

    FILE *in = fopen(path, "r");
    CHECK(in != NULL);
    int next_line[4] = {0}, groups[4] = {0}, lines = 0;
    char text[160];
    while (fgets(text, sizeof text, in)) {
        long id;
        int number;
        char letter;
        char filler[80];
        lines++;
        if (sscanf(text, "T%ld line %d %79s", &id, &number, filler) == 3 && strstr(text, " line ")) {
            CHECK(id >= 0 && id < 4 && number == next_line[id]); /* a thread's lines are in order, none lost or doubled */
            CHECK(strlen(filler) == (size_t)(10 + number % 50));
            next_line[id]++;
        } else if (sscanf(text, "T%ld group %d %c", &id, &number, &letter) == 3 && letter == 'a') {
            char second[160], third[160];
            CHECK(fgets(second, sizeof second, in) && fgets(third, sizeof third, in));
            lines += 2;
            char expected[80];
            snprintf(expected, sizeof expected, "T%ld group %04d b\n", id, number);
            CHECK(strcmp(second, expected) == 0 && strcmp(third, "tail\n") == 0); /* the group was not split */
            groups[id]++;
        } else {
            fprintf(stderr, "pthreads: unexpected line in the shared file: %s", text);
            exit(1);
        }
    }
    CHECK(fclose(in) == 0);
    for (int i = 0; i < 4; i++) {
        CHECK(next_line[i] == 250 && groups[i] == 10);
    }
    CHECK(lines == 4 * 250 + 4 * 10 * 3);
    CHECK(unlink(path) == 0);
    printf("pthreads: stdio: %d lines from 4 threads into one stream, all whole, in order, flockfile groups intact\n", lines);
}

/* fwide changes the same orientation field that fgetwc/fputwc read under the
 * stream lock. It must take that lock itself: an unlocked read-modify-write
 * races with a thread doing wide I/O. Holding the stream proves it blocks. */
struct fwide_probe {
    FILE *stream;
    int started;
    int done;
    int result;
};

static void *fwide_worker(void *argument)
{
    struct fwide_probe *probe = argument;
    __atomic_store_n(&probe->started, 1, __ATOMIC_RELEASE);
    probe->result = fwide(probe->stream, -1);
    __atomic_store_n(&probe->done, 1, __ATOMIC_RELEASE);
    return NULL;
}

static void test_fwide_lock(void)
{
    FILE *stream = fopen(DIR_PATH "/pthreads-fwide.txt", "w+");
    CHECK(stream != NULL);
    flockfile(stream);
    struct fwide_probe probe = {.stream = stream};
    pthread_t thread;
    CHECK(pthread_create(&thread, NULL, fwide_worker, &probe) == 0);
    WAIT_UNTIL(__atomic_load_n(&probe.started, __ATOMIC_ACQUIRE) == 1);
    usleep(50000);
    CHECK(__atomic_load_n(&probe.done, __ATOMIC_ACQUIRE) == 0); /* still waiting for the stream lock */
    funlockfile(stream);
    CHECK(pthread_join(thread, NULL) == 0);
    CHECK(__atomic_load_n(&probe.done, __ATOMIC_ACQUIRE) == 1 && probe.result == -1);
    CHECK(fwide(stream, 0) == -1); /* the worker's orientation is now visible */
    CHECK(fclose(stream) == 0);
    CHECK(unlink(DIR_PATH "/pthreads-fwide.txt") == 0);
    printf("pthreads: fwide waits for the stream lock and its orientation is visible\n");
}

/* A byte read must not change stream orientation until it owns the stream
 * lock. Otherwise a thread blocked on a locked wide stream can still flip it
 * to byte-oriented and corrupt another thread's character decode. */
struct fread_probe {
    FILE *stream;
    unsigned char byte;
    size_t result;
    int started;
    int done;
};

static void *fread_worker(void *argument)
{
    struct fread_probe *probe = argument;
    __atomic_store_n(&probe->started, 1, __ATOMIC_RELEASE);
    probe->result = fread(&probe->byte, 1, 1, probe->stream);
    __atomic_store_n(&probe->done, 1, __ATOMIC_RELEASE);
    return NULL;
}

static void test_fread_orientation_lock(void)
{
    FILE *writer = fopen(DIR_PATH "/pthreads-fread.txt", "wb");
    CHECK(writer != NULL && fputc('Q', writer) == 'Q' && fclose(writer) == 0);
    FILE *stream = fopen(DIR_PATH "/pthreads-fread.txt", "rb");
    CHECK(stream != NULL);
    flockfile(stream);
    struct fread_probe probe = {.stream = stream};
    pthread_t thread;
    CHECK(pthread_create(&thread, NULL, fread_worker, &probe) == 0);
    WAIT_UNTIL(__atomic_load_n(&probe.started, __ATOMIC_ACQUIRE) == 1);
    usleep(50000);
    CHECK(__atomic_load_n(&probe.done, __ATOMIC_ACQUIRE) == 0);
    CHECK(fwide(stream, 0) == 0); /* still byte-unset while fread waits for the lock */
    funlockfile(stream);
    CHECK(pthread_join(thread, NULL) == 0);
    CHECK(__atomic_load_n(&probe.done, __ATOMIC_ACQUIRE) == 1 && probe.result == 1 && probe.byte == 'Q');
    CHECK(fwide(stream, 0) == -1);
    CHECK(fclose(stream) == 0);
    CHECK(unlink(DIR_PATH "/pthreads-fread.txt") == 0);
    printf("pthreads: fread sets orientation only after taking the stream lock\n");
}

static int pipe_fds[2];
static char pipe_text[40000];
static size_t pipe_length;

static void *pipe_reader(void *argument)
{
    (void)argument;
    for (;;) {
        ssize_t n = read(pipe_fds[0], pipe_text + pipe_length, sizeof pipe_text - 1 - pipe_length);
        CHECK(n >= 0);
        if (n == 0) {
            break;
        }
        pipe_length += (size_t)n;
    }
    pipe_text[pipe_length] = 0;
    return NULL;
}

static FILE *pipe_stream;

#define PIPE_LINE "W%ld %04d ..........................\n"

static void *pipe_writer(void *argument)
{
    long id = (long)argument;
    for (int i = 0; i < 300; i++) {
        CHECK(fprintf(pipe_stream, PIPE_LINE, id, i) > 0);
    }
    return NULL;
}

/* Threads blocked on a full pipe and a thread blocked on an empty one, all
 * through stdio, while the stream's lock is taken by whichever is writing. */
static void test_stdio_through_a_pipe(void)
{
    CHECK(pipe(pipe_fds) == 0);
    pipe_stream = fdopen(pipe_fds[1], "w");
    CHECK(pipe_stream != NULL);
    pthread_t reader, writers[3];
    CHECK(pthread_create(&reader, NULL, pipe_reader, NULL) == 0);
    for (long i = 0; i < 3; i++) {
        CHECK(pthread_create(&writers[i], NULL, pipe_writer, (void *)i) == 0);
    }
    for (int i = 0; i < 3; i++) {
        CHECK(pthread_join(writers[i], NULL) == 0);
    }
    CHECK(fclose(pipe_stream) == 0); /* flushes and closes the write end: the reader sees end of file */
    CHECK(pthread_join(reader, NULL) == 0);
    CHECK(close(pipe_fds[0]) == 0);
    int next[3] = {0};
    int lines = 0;
    size_t line_length = (size_t)snprintf(NULL, 0, PIPE_LINE, 0L, 0) - 1; /* without the newline */
    CHECK(pipe_length == 900 * (line_length + 1));
    for (char *line = strtok(pipe_text, "\n"); line; line = strtok(NULL, "\n")) {
        long id;
        int number;
        CHECK(sscanf(line, "W%ld %d", &id, &number) == 2 && strlen(line) == line_length);
        CHECK(id >= 0 && id < 3 && number == next[id]);
        next[id]++;
        lines++;
    }
    CHECK(lines == 900 && next[0] == 300 && next[1] == 300 && next[2] == 300);
    printf("pthreads: stdio: 900 lines (%zu bytes) from 3 writer threads through a 4 KiB pipe to a reader thread, all whole\n", pipe_length);
}

static void *gmtime_user(void *argument)
{
    long year = (long)argument; /* 1970 + year */
    time_t when = (time_t)year * 365 * 86400 + 5 * 86400;
    struct tm *tm = gmtime(&when);
    char *tokens[4];
    char list[] = "w,x,y,z";
    tokens[0] = strtok(list, ",");
    for (int round = 0; round < 3; round++) {
        usleep(2000);
        sched_yield();
        CHECK(tm->tm_year + 1900 >= 1970 + (int)year && tm->tm_year + 1900 <= 1971 + (int)year); /* still this thread's result */
        tokens[round + 1] = strtok(NULL, ","); /* and still this thread's strtok position */
    }
    CHECK(strcmp(tokens[0], "w") == 0 && strcmp(tokens[1], "x") == 0 && strcmp(tokens[2], "y") == 0 && strcmp(tokens[3], "z") == 0);
    char expected[40];
    snprintf(expected, sizeof expected, "Unknown error %d", 9000 + (int)year);
    char *message = strerror(9000 + (int)year);
    usleep(2000);
    sched_yield();
    CHECK(strcmp(message, expected) == 0);
    return NULL;
}

static void test_thread_local_library_state(void)
{
    pthread_t t[3];
    for (long i = 0; i < 3; i++) {
        CHECK(pthread_create(&t[i], NULL, gmtime_user, (void *)(i * 10)) == 0);
    }
    for (int i = 0; i < 3; i++) {
        CHECK(pthread_join(t[i], NULL) == 0);
    }
    unsigned seed = 5, again = 5;
    CHECK(rand_r(&seed) == rand_r(&again) && rand_r(&seed) == rand_r(&again));
    printf("pthreads: libc: gmtime, strtok and strerror results are private to each thread; rand_r is repeatable\n");
}

/* ------------------------------------------------------------------ stacks */

static int (*volatile deeper)(int);
static char *deepest;

static int dive(int depth)
{
    volatile char frame[1000];
    frame[0] = (char)depth;
    if (depth == 0) {
        deepest = (char *)&frame[0];
        return 0;
    }
    return deeper(depth - 1) + frame[0] % 2; /* not a tail call, and not foldable into a loop */
}

static char *stack_start;
static size_t stack_used;

static void *dive_thread(void *argument)
{
    char marker;
    stack_start = &marker;
    deeper = dive;
    dive((int)(long)argument);
    stack_used = (size_t)(stack_start - deepest);
    return NULL;
}

static void test_stacks(void)
{
    pthread_attr_t attr;
    size_t size = 0;
    CHECK(pthread_attr_init(&attr) == 0);
    CHECK(pthread_attr_getstacksize(&attr, &size) == 0 && size == 65536);
    CHECK(pthread_attr_setstacksize(&attr, 100) == EINVAL);
    CHECK(pthread_attr_setstacksize(&attr, 64UL << 20) == EINVAL);

    pthread_t t;
    CHECK(pthread_create(&t, NULL, dive_thread, (void *)40L) == 0 && pthread_join(t, NULL) == 0); /* about 41 KiB of 64 KiB */
    size_t on_default = stack_used;
    CHECK(on_default > 38000 && on_default < 65536);

    CHECK(pthread_attr_setstacksize(&attr, 512 * 1024) == 0);
    CHECK(pthread_attr_getstacksize(&attr, &size) == 0 && size == 512 * 1024);
    CHECK(pthread_create(&t, &attr, dive_thread, (void *)400L) == 0 && pthread_join(t, NULL) == 0); /* about 400 KiB */
    CHECK(stack_used > 390000 && stack_used < 512 * 1024);

    /* A thread on a library-allocated stack can be detached too, and its stack is returned. */
    struct stoat_heap_stats before, after;
    stoat_heap_stats(&before);
    detached_done = 0;
    CHECK(pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED) == 0);
    CHECK(pthread_create(&t, &attr, detached_worker, NULL) == 0);
    WAIT_UNTIL(__atomic_load_n(&detached_done, __ATOMIC_SEQ_CST) == 1);
    usleep(20000);
    pthread_t reaper;
    CHECK(pthread_attr_destroy(&attr) == 0 && pthread_create(&reaper, NULL, wait_at_gate, NULL) == 0); /* creating reaps the finished one */
    CHECK(sem_post(&gate) == 0 && pthread_join(reaper, NULL) == 0);
    stoat_heap_stats(&after);
    CHECK(after.live_bytes == before.live_bytes);
    printf("pthreads: stacks: %zu bytes used of 64 KiB, %zu of a 512 KiB stack; a detached big-stack thread is reclaimed\n", on_default, stack_used);
}

/* ------------------------------------------------------------ measurements */

static void *nothing(void *argument)
{
    return argument;
}

static void measure(void)
{
    enum { ROUNDS = 200 };
    uint64_t start = stoat_monotonic_us();
    for (int i = 0; i < ROUNDS; i++) {
        pthread_t t;
        CHECK(pthread_create(&t, NULL, nothing, NULL) == 0 && pthread_join(t, NULL) == 0);
    }
    uint64_t create_join = (stoat_monotonic_us() - start) / ROUNDS;

    pthread_mutex_t m = PTHREAD_MUTEX_INITIALIZER;
    enum { LOCKS = 100000 };
    start = stoat_monotonic_us();
    for (int i = 0; i < LOCKS; i++) {
        pthread_mutex_lock(&m);
        pthread_mutex_unlock(&m);
    }
    uint64_t lock_ns = (stoat_monotonic_us() - start) * 1000 / LOCKS;

    start = stoat_monotonic_us();
    for (int i = 0; i < 20000; i++) {
        void *p = malloc(100);
        free(p);
    }
    uint64_t malloc_ns = (stoat_monotonic_us() - start) * 1000 / 20000;

    counter = 0;
    start = stoat_monotonic_us();
    run_four(increment_locked);
    uint64_t contended_us = stoat_monotonic_us() - start;
    CHECK(counter == 4 * INCREMENTS);
    printf("pthreads: MEASURE create+join %lu us per thread; uncontended lock+unlock %lu ns; malloc+free %lu ns; 4 threads x %d contended increments %lu us\n",
           (unsigned long)create_join, (unsigned long)lock_ns, (unsigned long)malloc_ns, INCREMENTS, (unsigned long)contended_us);
}

#define RUN(test)                  \
    do {                           \
        current_test = #test;      \
        test();                    \
    } while (0)

int main(void)
{
    pthread_t guard;
    pthread_attr_t detached;
    CHECK(pthread_attr_init(&detached) == 0 && pthread_attr_setdetachstate(&detached, PTHREAD_CREATE_DETACHED) == 0);
    CHECK(pthread_create(&guard, &detached, watchdog, NULL) == 0);
    CHECK(sem_init(&gate, 0, 0) == 0);

    RUN(test_create_join);
    RUN(test_pthread_exit);
    RUN(test_detached_threads);
    RUN(test_thread_limit_and_recycling); /* after the detached test: its 45 slots must have been recycled */
    RUN(test_mutex_exclusion);
    RUN(test_mutex_types);
    RUN(test_condvar_queue);
    RUN(test_condvar_broadcast_and_signal);
    RUN(test_condvar_timeouts);
    RUN(test_once);
    RUN(test_keys);
    RUN(test_rwlock);
    RUN(test_barrier);
    RUN(test_spinlock);
    RUN(test_semaphores);
    RUN(test_malloc);
    RUN(test_stdio_shared_file);
    RUN(test_fwide_lock);
    RUN(test_fread_orientation_lock);
    RUN(test_stdio_through_a_pipe);
    RUN(test_thread_local_library_state);
    RUN(test_stacks);
    RUN(measure);
    finished = 1;
    PASS("pthreads");
}
