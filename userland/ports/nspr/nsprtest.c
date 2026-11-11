/*
 * TigerOS NSPR guest test.
 *
 * Every call below is Mozilla NSPR's public API and resolves to NSPR 4.35's own
 * implementation linked into this executable. The program prints
 * `nspr: PASS <name>` / `nspr: FAIL <name>: <reason>` and a final summary; the
 * host harness reads those lines from the serial log.
 */
// tiger-stack: 256
#include <prcvar.h>
#include <prerror.h>
#include <prinit.h>
#include <prinrval.h>
#include <prlock.h>
#include <prmem.h>
#include <prio.h>
#include <prsystem.h>
#include <prthread.h>
#include <prtime.h>
#include <stdarg.h>
#include <stdio.h>
#include <string.h>

static int passed, failed;

static void check(const char *name, int ok, const char *format, ...)
{
    if (ok) {
        printf("nspr: PASS %s\n", name);
        passed++;
        return;
    }
    char reason[400];
    va_list arguments;
    va_start(arguments, format);
    vsnprintf(reason, sizeof reason, format, arguments);
    va_end(arguments);
    printf("nspr: FAIL %s: %s\n", name, reason);
    failed++;
}

static PRLock *lock;
static PRCondVar *condition;
static int counter;
static int cv_waiting, cv_go;

static void add_worker(void *argument)
{
    PR_Lock(lock);
    counter += (int)(long)argument;
    PR_Unlock(lock);
}

static void condition_worker(void *argument)
{
    (void)argument;
    PR_Lock(lock);
    cv_waiting = 1;
    PR_NotifyCondVar(condition);
    while (!cv_go) {
        if (PR_WaitCondVar(condition, PR_MillisecondsToInterval(2000)) == PR_FAILURE) {
            break;
        }
    }
    PR_Unlock(lock);
}

static void test_initialization(void)
{
    PR_Init(PR_USER_THREAD, PR_PRIORITY_NORMAL, 0);
    check("prinit", PR_Initialized() == PR_TRUE, "PR_Initialized() is false");
    check("version", strcmp(PR_GetVersion(), "4.35") == 0, "PR_GetVersion()=%s", PR_GetVersion());

    char info[SYS_INFO_BUFFER_LENGTH] = {0};
    PRStatus status = PR_GetSystemInfo(PR_SI_SYSNAME, info, sizeof info);
    check("system-name", status == PR_SUCCESS && info[0] != 0, "status=%d name=[%s]", (int)status, info);

    memset(info, 0, sizeof info);
    status = PR_GetSystemInfo(PR_SI_ARCHITECTURE, info, sizeof info);
    check("system-architecture", status == PR_SUCCESS && strstr(info, "86") != NULL, "status=%d arch=[%s]", (int)status, info);
    check("page-size", PR_GetPageSize() == 4096, "PR_GetPageSize()=%d", (int)PR_GetPageSize());
    check("processor-count", PR_GetNumberOfProcessors() == 1, "PR_GetNumberOfProcessors()=%d", (int)PR_GetNumberOfProcessors());
}

static void test_time_and_sleep(void)
{
    PRTime now = PR_Now();
    check("pr-now", now > 0, "PR_Now()=%lld", (long long)now);
    check("interval-conversion", PR_IntervalToMilliseconds(PR_MillisecondsToInterval(250)) == 250, "250 ms did not round-trip");

    PRIntervalTime start = PR_IntervalNow();
    PRStatus slept = PR_Sleep(PR_MillisecondsToInterval(80));
    PRIntervalTime elapsed = PR_IntervalNow() - start;
    unsigned milliseconds = PR_IntervalToMilliseconds(elapsed);
    check("pr-sleep", slept == PR_SUCCESS && milliseconds >= 50 && milliseconds < 5000, "status=%d elapsed=%u ms", (int)slept, milliseconds);
}

static void test_locks_and_threads(void)
{
    lock = PR_NewLock();
    condition = lock ? PR_NewCondVar(lock) : NULL;
    check("lock-create", lock != NULL && condition != NULL, "PR_NewLock/PR_NewCondVar returned NULL");
    PR_Lock(lock);
    PR_Unlock(lock);

    counter = 0;
    PRThread *threads[4] = {0};
    int created = 1;
    for (int index = 0; index < 4; index++) {
        threads[index] = PR_CreateThread(PR_USER_THREAD, add_worker, (void *)(long)(index + 1), PR_PRIORITY_NORMAL, PR_GLOBAL_THREAD,
                                         PR_JOINABLE_THREAD, 0);
        if (!threads[index]) {
            created = 0;
        }
    }
    int joined = 1;
    for (int index = 0; index < 4; index++) {
        if (threads[index] && PR_JoinThread(threads[index]) != PR_SUCCESS) {
            joined = 0;
        }
    }
    check("threads-and-locks", created && joined && counter == 10, "created=%d joined=%d counter=%d", created, joined, counter);

    /* Sequential create/join rounds exercise thread-slot reuse: TigerOS allows
     * 16 live threads per process, so a leak here would fail after a few rounds. */
    int reuse_ok = 1;
    counter = 0;
    for (int round = 0; round < 20; round++) {
        PRThread *first = PR_CreateThread(PR_USER_THREAD, add_worker, (void *)1, PR_PRIORITY_NORMAL, PR_GLOBAL_THREAD, PR_JOINABLE_THREAD, 0);
        PRThread *second = PR_CreateThread(PR_USER_THREAD, add_worker, (void *)1, PR_PRIORITY_NORMAL, PR_GLOBAL_THREAD, PR_JOINABLE_THREAD, 0);
        if (!first || !second) {
            reuse_ok = 0;
            break;
        }
        if (PR_JoinThread(first) != PR_SUCCESS || PR_JoinThread(second) != PR_SUCCESS) {
            reuse_ok = 0;
            break;
        }
    }
    check("thread-reuse", reuse_ok && counter == 40, "ok=%d counter=%d (wanted 40)", reuse_ok, counter);

    cv_waiting = cv_go = 0;
    PRThread *waiter = PR_CreateThread(PR_USER_THREAD, condition_worker, NULL, PR_PRIORITY_NORMAL, PR_GLOBAL_THREAD, PR_JOINABLE_THREAD, 0);
    int signalled = 0;
    if (waiter) {
        PR_Lock(lock);
        while (!cv_waiting) {
            PR_WaitCondVar(condition, PR_MillisecondsToInterval(2000));
        }
        cv_go = 1;
        PR_NotifyCondVar(condition);
        PR_Unlock(lock);
        signalled = PR_JoinThread(waiter) == PR_SUCCESS;
    }
    check("condvar", waiter != NULL && signalled && cv_waiting && cv_go, "waiter=%p joined=%d waiting=%d go=%d", (void *)waiter, signalled, cv_waiting, cv_go);

    cv_go = 0;
    PR_Lock(lock);
    PRIntervalTime timeout_start = PR_IntervalNow();
    PRStatus timed = PR_WaitCondVar(condition, PR_MillisecondsToInterval(30));
    unsigned timeout_ms = PR_IntervalToMilliseconds(PR_IntervalNow() - timeout_start);
    PR_Unlock(lock);
    /* NSPR's PR_WaitCondVar deliberately maps ETIMEDOUT to success; its
     * implementation comments "NSPR doesn't report timeouts". The observable
     * contract is that the wait returns after the requested interval. */
    check("condvar-timeout", timed == PR_SUCCESS && timeout_ms >= 20 && timeout_ms < 5000,
          "status=%d elapsed=%u ms", (int)timed, timeout_ms);
}

static void test_file_io(void)
{
    const char *path = "/tmp/nspr-runtime.txt";
    const char payload[] = "Mozilla NSPR running natively on TigerOS";
    PR_Delete(path);

    PRFileDesc *file = PR_Open(path, PR_RDWR | PR_CREATE_FILE | PR_TRUNCATE, 0600);
    check("file-open", file != NULL, "PR_Open failed: error=%d", PR_GetError());
    if (!file) {
        return;
    }
    PRInt32 written = PR_Write(file, payload, (PRInt32)sizeof payload - 1);
    check("file-write", written == (PRInt32)sizeof payload - 1, "PR_Write returned %d", (int)written);
    check("file-seek", PR_Seek(file, 0, PR_SEEK_SET) == 0, "PR_Seek failed");

    char buffer[64] = {0};
    PRInt32 got = PR_Read(file, buffer, (PRInt32)sizeof buffer - 1);
    check("file-read", got == (PRInt32)sizeof payload - 1 && memcmp(buffer, payload, sizeof payload - 1) == 0, "PR_Read returned %d, content=[%s]", (int)got,
          buffer);
    check("file-close", PR_Close(file) == PR_SUCCESS, "PR_Close failed");

    PRFileInfo info;
    check("file-info", PR_GetFileInfo(path, &info) == PR_SUCCESS && info.size == sizeof payload - 1, "the stat size does not match the payload");
    check("file-delete", PR_Delete(path) == PR_SUCCESS, "PR_Delete failed");
}

static void test_pipe_and_poll(void)
{
    PRFileDesc *read_end = NULL;
    PRFileDesc *write_end = NULL;
    PRStatus created = PR_CreatePipe(&read_end, &write_end);
    check("pipe-create", created == PR_SUCCESS && read_end && write_end, "PR_CreatePipe status=%d", (int)created);
    if (created != PR_SUCCESS || !read_end || !write_end) {
        return;
    }
    const char byte = 'T';
    check("pipe-write", PR_Write(write_end, &byte, 1) == 1, "PR_Write failed");

    PRPollDesc descriptor = {read_end, PR_POLL_READ, 0};
    PRInt32 ready = PR_Poll(&descriptor, 1, PR_MillisecondsToInterval(1000));
    check("poll-readable", ready == 1 && (descriptor.out_flags & PR_POLL_READ) != 0, "PR_Poll returned %d, flags=%#x", (int)ready, descriptor.out_flags);

    char received = 0;
    check("pipe-read", PR_Read(read_end, &received, 1) == 1 && received == 'T', "PR_Read returned %#x", received);
    PR_Close(read_end);
    PR_Close(write_end);
}

static void test_error_mapping(void)
{
    PRFileDesc *missing = PR_Open("/tmp/nspr-definitely-missing-file", PR_RDONLY, 0);
    check("error-mapping", missing == NULL && PR_GetError() == PR_FILE_NOT_FOUND_ERROR, "PR_Open=%p error=%d", (void *)missing, PR_GetError());
}

static void test_private_data_and_memory(void)
{
    PRUintn key = 0;
    PRStatus made = PR_NewThreadPrivateIndex(&key, NULL);
    int private_ok = 0;
    if (made == PR_SUCCESS) {
        PR_SetThreadPrivate(key, (void *)0x5a5a);
        private_ok = PR_GetThreadPrivate(key) == (void *)0x5a5a;
    }
    check("thread-private", made == PR_SUCCESS && private_ok, "status=%d value=%p", (int)made, PR_GetThreadPrivate(key));

    int memory_ok = 1;
    for (int round = 0; round < 200; round++) {
        unsigned char *block = PR_Malloc(1024);
        if (!block) {
            memory_ok = 0;
            break;
        }
        memset(block, round & 0xff, 1024);
        PR_Free(block);
    }
    check("pr-malloc", memory_ok, "PR_Malloc failed");
}

int main(void)
{
    printf("nspr: START version=%s\n", PR_VERSION);
    test_initialization();
    test_time_and_sleep();
    test_locks_and_threads();
    test_file_io();
    test_pipe_and_poll();
    test_error_mapping();
    test_private_data_and_memory();
    printf("nspr: SUMMARY pass=%d fail=%d\n", passed, failed);
    printf("nspr: DONE\n");
    return failed == 0 ? 0 : 1;
}
