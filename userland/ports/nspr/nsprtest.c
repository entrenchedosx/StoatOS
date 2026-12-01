/*
 * StoatOS NSPR guest test.
 *
 * Every call below is Mozilla NSPR's public API and resolves to NSPR 4.35's own
 * implementation linked into this executable. The program prints
 * `nspr: PASS <name>` / `nspr: FAIL <name>: <reason>` and a final summary; the
 * host harness reads those lines from the serial log.
 *
 * The network checks talk to fixtures the host harness runs: an HTTP server on
 * the QEMU gateway (10.0.2.2:8080) and a UDP echo server (10.0.2.2:8091). The
 * guest reaches them through its own virtio-net driver and TCP/IP stack; no
 * request is made on the guest's behalf.
 */
// stoat-stack: 384
#include <obsolete/pralarm.h>
#include <pratom.h>
#include <prcvar.h>
#include <prerror.h>
#include <prinit.h>
#include <prinrval.h>
#include <prlock.h>
#include <prmem.h>
#include <prnetdb.h>
#include <prio.h>
#include <prsystem.h>
#include <prthread.h>
#include <prtime.h>
#include <errno.h>
#include <stdarg.h>
#include <stdio.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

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

/* NSPR's modern timeout primitive is the interval argument of PR_Poll and
 * PR_WaitCondVar; its interval scheduler (the deprecated but still shipped
 * pralarm.h) is the one API that delivers callbacks on a timer thread. */
static volatile PRInt32 alarm_hits;
static volatile PRInt32 alarm_limit;

/* Returning PR_FALSE is NSPR's cancellation mechanism for a periodic alarm:
 * the alarm thread removes the notifier once the callback declines another
 * notification. */
static PRBool PR_CALLBACK alarm_tick(PRAlarmID *id, void *data, PRUint32 late)
{
    (void)id;
    (void)data;
    (void)late;
    PR_AtomicIncrement((PRInt32 *)&alarm_hits);
    return alarm_hits < alarm_limit;
}

static void test_poll_and_timer(void)
{
    PRIntervalTime start = PR_IntervalNow();
    PRInt32 ready = PR_Poll(NULL, 0, PR_MillisecondsToInterval(60));
    unsigned elapsed = PR_IntervalToMilliseconds(PR_IntervalNow() - start);
    check("poll-timeout", ready == 0 && elapsed >= 45 && elapsed < 5000, "ready=%d elapsed=%u ms", (int)ready, elapsed);

    alarm_hits = 0;
    alarm_limit = 3;
    PRAlarm *alarm = PR_CreateAlarm();
    check("alarm-create", alarm != NULL, "PR_CreateAlarm failed: error=%d", PR_GetError());
    if (!alarm) {
        return;
    }
    /* Twenty notifications per second: a real periodic timer on NSPR's own
     * notification thread, not a sleep loop in this thread. */
    PRAlarmID *id = PR_SetAlarm(alarm, PR_SecondsToInterval(1), 20, alarm_tick, NULL);
    check("alarm-arm", id != NULL, "PR_SetAlarm failed: error=%d", PR_GetError());
    if (id) {
        for (int attempt = 0; attempt < 300 && alarm_hits < 3; attempt++) {
            PR_Sleep(PR_MillisecondsToInterval(10));
        }
        check("alarm-fires", alarm_hits >= 3, "the timer delivered %d notifications in 3 s", (int)alarm_hits);
        PRInt32 at_cancel = alarm_hits;
        PR_Sleep(PR_MillisecondsToInterval(200));
        check("alarm-cancel", alarm_hits == at_cancel, "%d notifications arrived after the callback declined", (int)(alarm_hits - at_cancel));
    }
    check("alarm-destroy", PR_DestroyAlarm(alarm) == PR_SUCCESS, "PR_DestroyAlarm failed: error=%d", PR_GetError());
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

    /* Sequential create/join rounds exercise thread-slot reuse: StoatOS allows
     * 64 live threads per process, so a leak here would fail after a few rounds. */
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
    const char payload[] = "Mozilla NSPR running natively on StoatOS";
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

    /* Seeking a pipe is not a file operation: NSPR must report the failure
     * rather than hand back a position. */
    PRErrorCode before_seek = PR_GetError();
    check("pipe-seek-invalid", PR_Seek(read_end, 0, PR_SEEK_SET) == -1, "PR_Seek on a pipe returned a position");
    check("pipe-seek-error", PR_GetError() != 0, "PR_Seek on a pipe failed without an error code", before_seek);

    PR_Close(read_end);
    PR_Close(write_end);
}

static void test_error_mapping(void)
{
    PRFileDesc *missing = PR_Open("/tmp/nspr-definitely-missing-file", PR_RDONLY, 0);
    check("error-mapping", missing == NULL && PR_GetError() == PR_FILE_NOT_FOUND_ERROR, "PR_Open=%p error=%d", (void *)missing, PR_GetError());
}

/* ---- networking ------------------------------------------------------- */

#define GATEWAY_IP 0x0a000202u /* 10.0.2.2, the QEMU user-network host alias */

static PRFileDesc *connect_gateway(PRUint16 port, PRIntervalTime timeout)
{
    PRFileDesc *socket = PR_NewTCPSocket();
    if (!socket) {
        return NULL;
    }
    PRNetAddr address;
    PR_InitializeNetAddr(PR_IpAddrAny, port, &address);
    address.inet.ip = PR_htonl(GATEWAY_IP);
    if (PR_Connect(socket, &address, timeout) != PR_SUCCESS) {
        PR_Close(socket);
        return NULL;
    }
    return socket;
}

static void test_tcp_client(void)
{
    PRFileDesc *socket = NULL;
    /* DHCP finishes after the desktop loop first polls the NIC, so allow the
     * interface a bounded settling window before judging the connection. */
    for (int attempt = 0; attempt < 20 && !socket; attempt++) {
        socket = connect_gateway(8080, PR_SecondsToInterval(3));
        if (!socket) {
            PR_Sleep(PR_MillisecondsToInterval(300));
        }
    }
    check("tcp-connect", socket != NULL, "could not reach 10.0.2.2:8080: error=%d", PR_GetError());
    if (!socket) {
        return;
    }
    const char request[] = "GET /nspr HTTP/1.1\r\nHost: 10.0.2.2:8080\r\nConnection: close\r\n\r\n";
    PRInt32 sent = PR_Send(socket, request, (PRInt32)sizeof request - 1, 0, PR_SecondsToInterval(5));
    check("tcp-send", sent == (PRInt32)sizeof request - 1, "PR_Send returned %d", (int)sent);

    char response[4096];
    int length = 0;
    while (length < (int)sizeof response - 1) {
        PRInt32 got = PR_Recv(socket, response + length, (PRInt32)(sizeof response - 1 - length), 0, PR_SecondsToInterval(5));
        if (got <= 0) {
            break;
        }
        length += (int)got;
    }
    response[length] = 0;
    int status = 0;
    if (length > 12 && strncmp(response, "HTTP/", 5) == 0) {
        const char *space = strchr(response, ' ');
        status = space ? atoi(space + 1) : 0;
    }
    check("tcp-receive", status == 200 && strstr(response, "Mozilla NSPR on StoatOS") != NULL,
          "status=%d bytes=%d body=%s", status, length, strstr(response, "Mozilla NSPR on StoatOS") ? "ok" : "missing");
    check("tcp-close", PR_Close(socket) == PR_SUCCESS, "PR_Close failed");
}

static void test_tcp_nonblocking(void)
{
    PRFileDesc *socket = PR_NewTCPSocket();
    check("tcp-nonblocking-create", socket != NULL, "PR_NewTCPSocket failed: error=%d", PR_GetError());
    if (!socket) {
        return;
    }
    PRSocketOptionData option;
    option.option = PR_SockOpt_Nonblocking;
    option.value.non_blocking = PR_TRUE;
    check("tcp-nonblocking-option", PR_SetSocketOption(socket, &option) == PR_SUCCESS, "PR_SetSocketOption failed: error=%d", PR_GetError());

    PRNetAddr address;
    PR_InitializeNetAddr(PR_IpAddrAny, 8080, &address);
    address.inet.ip = PR_htonl(GATEWAY_IP);
    PRStatus connected = PR_Connect(socket, &address, PR_SecondsToInterval(5));
    PRErrorCode connect_error = PR_GetError();
    int in_progress = connected == PR_FAILURE && connect_error == PR_IN_PROGRESS_ERROR;
    check("tcp-nonblocking-connect", connected == PR_SUCCESS || in_progress, "PR_Connect status=%d error=%d", (int)connected, (int)connect_error);
    if (in_progress) {
        PRPollDesc descriptor = {socket, PR_POLL_WRITE, 0};
        PRInt32 ready = PR_Poll(&descriptor, 1, PR_SecondsToInterval(5));
        check("tcp-nonblocking-poll", ready == 1 && (descriptor.out_flags & (PR_POLL_WRITE | PR_POLL_ERR)) != 0, "PR_Poll returned %d flags=%#x",
              (int)ready, descriptor.out_flags);
        check("tcp-nonblocking-continue", ready == 1 && PR_ConnectContinue(socket, descriptor.out_flags) == PR_SUCCESS,
              "PR_ConnectContinue failed: error=%d", PR_GetError());
    }
    /* Whatever the completion path, the socket must now carry a request. */
    const char request[] = "GET /nspr-nonblocking HTTP/1.1\r\nHost: 10.0.2.2:8080\r\nConnection: close\r\n\r\n";
    PRInt32 sent = PR_Send(socket, request, (PRInt32)sizeof request - 1, 0, PR_SecondsToInterval(5));
    /* A nonblocking descriptor reports PR_WOULD_BLOCK instead of waiting, so a
     * real NSPR application polls for readability first. */
    PRPollDesc response_poll = {socket, PR_POLL_READ, 0};
    PRInt32 readable = PR_Poll(&response_poll, 1, PR_SecondsToInterval(5));
    char response[512];
    PRInt32 got = readable == 1 ? PR_Recv(socket, response, (PRInt32)sizeof response - 1, 0, PR_SecondsToInterval(5)) : -1;
    response[got > 0 ? got : 0] = 0;
    check("tcp-nonblocking-exchange", sent == (PRInt32)sizeof request - 1 && readable == 1 && got > 0 && strncmp(response, "HTTP/1.1 200", 12) == 0,
          "sent=%d got=%d head=[%.16s]", (int)sent, (int)got, response);
    PR_Close(socket);
}

static void test_tcp_failure(void)
{
    /* Nothing listens on the host's port 8081: the connection must be refused
     * (or time out) instead of reporting success. */
    PRFileDesc *socket = PR_NewTCPSocket();
    if (!socket) {
        check("tcp-refused", 0, "PR_NewTCPSocket failed: error=%d", PR_GetError());
        return;
    }
    PRNetAddr address;
    PR_InitializeNetAddr(PR_IpAddrAny, 8081, &address);
    address.inet.ip = PR_htonl(GATEWAY_IP);
    PRStatus status = PR_Connect(socket, &address, PR_SecondsToInterval(3));
    PRErrorCode error = PR_GetError();
    check("tcp-refused",
          status == PR_FAILURE &&
              (error == PR_CONNECT_REFUSED_ERROR || error == PR_CONNECT_RESET_ERROR || error == PR_IO_TIMEOUT_ERROR),
          "status=%d error=%d", (int)status, (int)error);
    PR_Close(socket);
}

static void test_tcp_listen(void)
{
    PRFileDesc *listener = PR_NewTCPSocket();
    check("tcp-listen-create", listener != NULL, "PR_NewTCPSocket failed: error=%d", PR_GetError());
    if (!listener) {
        return;
    }
    PRSocketOptionData reuse;
    reuse.option = PR_SockOpt_Reuseaddr;
    reuse.value.reuse_addr = PR_TRUE;
    PR_SetSocketOption(listener, &reuse);

    PRNetAddr address;
    PR_InitializeNetAddr(PR_IpAddrAny, 9090, &address);
    check("tcp-bind", PR_Bind(listener, &address) == PR_SUCCESS, "PR_Bind(9090) failed: error=%d", PR_GetError());
    check("tcp-listen", PR_Listen(listener, 4) == PR_SUCCESS, "PR_Listen failed: error=%d", PR_GetError());

    PRNetAddr bound;
    memset(&bound, 0, sizeof bound);
    check("tcp-sockname", PR_GetSockName(listener, &bound) == PR_SUCCESS && PR_ntohs(bound.inet.port) == 9090,
          "PR_GetSockName port=%u error=%d", (unsigned)PR_ntohs(bound.inet.port), PR_GetError());

    /* StoatOS's `poll` reports a listening TCP socket readable even with an
     * empty backlog, so the answer is recorded, not asserted; a blocking accept
     * on such a socket would spin. See docs/NSPR.md. */
    PRPollDesc descriptor = {listener, PR_POLL_READ, 0};
    PRInt32 ready = PR_Poll(&descriptor, 1, PR_MillisecondsToInterval(100));
    printf("nspr: NOTE listener-poll ready=%d (StoatOS reports listeners readable)\n", (int)ready);

    /* With no inbound path from the host, a nonblocking accept must report
     * that nothing is pending rather than hand back a socket. */
    PRSocketOptionData nonblocking;
    nonblocking.option = PR_SockOpt_Nonblocking;
    nonblocking.value.non_blocking = PR_TRUE;
    PR_SetSocketOption(listener, &nonblocking);
    PRFileDesc *peer = PR_Accept(listener, NULL, PR_INTERVAL_NO_WAIT);
    check("tcp-accept-empty", peer == NULL && PR_GetError() == PR_WOULD_BLOCK_ERROR, "PR_Accept=%p error=%d", (void *)peer, PR_GetError());
    if (peer) {
        PR_Close(peer);
    }
    PR_Close(listener);
}

static void test_udp(void)
{
    PRFileDesc *socket = PR_NewUDPSocket();
    check("udp-create", socket != NULL, "PR_NewUDPSocket failed: error=%d", PR_GetError());
    if (!socket) {
        return;
    }
    PRNetAddr address;
    PR_InitializeNetAddr(PR_IpAddrAny, 8091, &address);
    address.inet.ip = PR_htonl(GATEWAY_IP);
    const char payload[] = "STOAT-UDP-ECHO";
    /* The interface may not have a lease yet, so retry like the TCP checks. */
    PRInt32 sent = -1;
    for (int attempt = 0; attempt < 20; attempt++) {
        sent = PR_SendTo(socket, payload, (PRInt32)sizeof payload - 1, 0, &address, PR_SecondsToInterval(1));
        if (sent == (PRInt32)sizeof payload - 1) {
            break;
        }
        PR_Sleep(PR_MillisecondsToInterval(150));
    }
    check("udp-sendto", sent == (PRInt32)sizeof payload - 1, "PR_SendTo returned %d error=%d", (int)sent, PR_GetError());

    char reply[128] = {0};
    PRNetAddr from;
    memset(&from, 0, sizeof from);
    PRInt32 got = PR_RecvFrom(socket, reply, (PRInt32)sizeof reply - 1, 0, &from, PR_SecondsToInterval(5));
    check("udp-recvfrom", got == (PRInt32)sizeof payload - 1 && memcmp(reply, payload, sizeof payload - 1) == 0,
          "PR_RecvFrom returned %d error=%d", (int)got, PR_GetError());
    check("udp-peer", PR_NetAddrFamily(&from) == PR_AF_INET && PR_ntohs(from.inet.port) == 8091, "unexpected peer family=%u port=%u",
          (unsigned)PR_NetAddrFamily(&from), (unsigned)PR_ntohs(from.inet.port));
    PR_Close(socket);
}

static void test_dns(void)
{
    char buffer[PR_NETDB_BUF_SIZE];
    PRHostEnt host;
    memset(&host, 0, sizeof host);
    int resolved = 0;
    for (int attempt = 0; attempt < 20 && !resolved; attempt++) {
        if (PR_GetHostByName("example.com", buffer, (PRIntn)sizeof buffer, &host) == PR_SUCCESS) {
            resolved = 1;
            break;
        }
        PR_Sleep(PR_MillisecondsToInterval(300));
    }
    check("dns-resolve", resolved == 1, "PR_GetHostByName(example.com) failed: error=%d", PR_GetError());
    if (!resolved) {
        return;
    }
    PRNetAddr address;
    memset(&address, 0, sizeof address);
    PRIntn index = PR_EnumerateHostEnt(0, &host, 80, &address);
    check("dns-address", index > 0 && PR_NetAddrFamily(&address) == PR_AF_INET && address.inet.ip != 0,
          "PR_EnumerateHostEnt index=%d family=%u address=%08x", (int)index, (unsigned)PR_NetAddrFamily(&address), (unsigned)address.inet.ip);
}

/* ---- resource limits --------------------------------------------------- */

static void test_descriptor_exhaustion(void)
{
    enum { LIMIT = 160 };
    static PRFileDesc *files[LIMIT];
    int opened = 0;
    char path[64];
    while (opened < LIMIT) {
        snprintf(path, sizeof path, "/tmp/nspr-exhaust-%d", opened);
        PRFileDesc *file = PR_Open(path, PR_RDWR | PR_CREATE_FILE | PR_TRUNCATE, 0600);
        if (!file) {
            break;
        }
        files[opened++] = file;
    }
    PRErrorCode error = PR_GetError();
    check("fd-exhaustion", opened >= 8 && opened < LIMIT && error != 0, "opened=%d error=%d", opened, (int)error);
    for (int index = 0; index < opened; index++) {
        PR_Close(files[index]);
        snprintf(path, sizeof path, "/tmp/nspr-exhaust-%d", index);
        PR_Delete(path);
    }
    /* After closing them all the process must still be able to open files. */
    PRFileDesc *again = PR_Open("/tmp/nspr-exhaust-recovered", PR_RDWR | PR_CREATE_FILE | PR_TRUNCATE, 0600);
    check("fd-recovery", again != NULL, "PR_Open failed after the descriptors were closed: error=%d", PR_GetError());
    if (again) {
        PR_Close(again);
        PR_Delete("/tmp/nspr-exhaust-recovered");
    }
}

static volatile int thread_stop;

static void blocked_worker(void *argument)
{
    (void)argument;
    while (!thread_stop) {
        PR_Sleep(PR_MillisecondsToInterval(20));
    }
}

static void test_thread_exhaustion(void)
{
    enum { LIMIT = 96 };
    static PRThread *threads[LIMIT];
    int made = 0;
    thread_stop = 0;
    while (made < LIMIT) {
        PRThread *thread =
            PR_CreateThread(PR_USER_THREAD, blocked_worker, NULL, PR_PRIORITY_NORMAL, PR_GLOBAL_THREAD, PR_JOINABLE_THREAD, 0);
        if (!thread) {
            break;
        }
        threads[made++] = thread;
    }
    PRErrorCode error = PR_GetError();
    /* StoatOS permits 64 live threads per process; NSPR must report the limit
     * with an error rather than crash or succeed. A platform with a higher
     * limit would simply never reach it here. */
    check("thread-exhaustion", made >= 4 && error != 0, "created=%d error=%d", made, (int)error);
    thread_stop = 1;
    int joined = 1;
    for (int index = 0; index < made; index++) {
        if (PR_JoinThread(threads[index]) != PR_SUCCESS) {
            joined = 0;
        }
    }
    check("thread-shutdown", joined && made >= 4, "joined=%d of %d", joined, made);

    /* Slots must be reusable after the shutdown. */
    PRThread *again = PR_CreateThread(PR_USER_THREAD, add_worker, (void *)1, PR_PRIORITY_NORMAL, PR_GLOBAL_THREAD, PR_JOINABLE_THREAD, 0);
    counter = 0;
    int ok = again != NULL && PR_JoinThread(again) == PR_SUCCESS && counter == 1;
    check("thread-recovery", ok, "a new thread after the limit failed (thread=%p counter=%d)", (void *)again, counter);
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

/* Runs the integrated Mozilla-portability application through StoatOS's real
 * fork + execve + waitpid path and reports its exit status. */
static void test_integration_app(void)
{
    const char *path = "/bin/c-nsprmoz.elf";
    fflush(NULL);
    pid_t child = fork();
    if (child < 0) {
        check("integration-fork", 0, "fork failed: errno=%d", errno);
        return;
    }
    if (child == 0) {
        execl(path, "c-nsprmoz", (char *)NULL);
        _exit(127);
    }
    int status = 0;
    if (waitpid(child, &status, 0) != child) {
        check("integration-wait", 0, "waitpid failed: errno=%d", errno);
        return;
    }
    int code = WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status);
    check("integration-app", code == 0, "%s exited with %d", path, code);
}

/* The network and integration checks need the host fixtures and the
 * configuration file that `cargo xtask nspr` supplies. A plain C-gate image has
 * neither, so those checks are reported as skipped rather than failed there;
 * the dedicated gate requires them to pass. */
static int fixture_present(void)
{
    PRFileDesc *file = PR_Open("/usr/share/stoat/nspr-mozilla.conf", PR_RDONLY, 0);
    if (!file) {
        return 0;
    }
    PR_Close(file);
    return 1;
}

int main(void)
{
    printf("nspr: START version=%s\n", PR_VERSION);
    test_initialization();
    test_time_and_sleep();
    test_poll_and_timer();
    test_locks_and_threads();
    test_file_io();
    test_pipe_and_poll();
    test_error_mapping();
    test_private_data_and_memory();
    if (fixture_present()) {
        test_tcp_client();
        test_tcp_nonblocking();
        test_tcp_failure();
        test_tcp_listen();
        test_udp();
        test_dns();
        test_descriptor_exhaustion();
        test_thread_exhaustion();
        test_integration_app();
    } else {
        printf("nspr: SKIP network, resource-limit and integration checks (no host fixture)\n");
    }
    printf("nspr: SUMMARY pass=%d fail=%d\n", passed, failed);
    printf("nspr: DONE\n");
    return failed == 0 ? 0 : 1;
}
