/* Kernel-enforced sandbox acceptance test for the Firefox foundation suite.
 *
 * A trusted supervisor starts restricted content processes with
 * tiger_spawn_sandbox(). The children are hostile on purpose: they name files
 * outside their root, try to leave it with "..", read kernel logs, kill their
 * parent, exec a different binary, start a peer, exhaust memory and create
 * threads without bound. Every one of those attempts must be refused by the
 * kernel, and the supervisor verifies its own continued existence.
 *
 * The supervisor also checks the kernel's view (/sys/sandbox) and proves the
 * broker model: a descriptor the supervisor opened outside the root *does* work
 * inside the child, because it is an explicit authorised handle, while naming
 * the same path in the child does not.
 */
// tiger-stack: 128
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <tiger/syscall.h>
#include <tiger/tiger.h>
#include <unistd.h>

#define ROOT "/tmp/ffbox"
#define CHILD "/bin/c-ff-sandbox.elf"
#define INSIDE ROOT "/inside.txt"
#define OUTSIDE "/tmp/ff-outside.txt"
#define OUTSIDE_MISSING "/tmp/ff-outside-missing.txt"
#define SECRET "/home/tiger/ff-secret.txt"
#define OUTSIDE_SOCK "/tmp/ff-outside.sock"
#define CLAIMED_SOCK "/tmp/ff-child-claimed.sock"
#define BROKER_SHM "/ff-broker-shm"
#define CHILD_SHM "/ff-child-shm"

static int failures;
static int checks;

static void ok(const char *name)
{
    checks++;
    printf("OK %s\n", name);
}

/* A denied-but-existing path and a denied-but-nonexistent path must produce the
 * same answer: EACCES, no descriptor, no attributes. Anything else is an
 * existence oracle for paths the caller is not allowed to name. */
static void expect_errno_pair(const char *name, int first, int second, int wanted)
{
    checks++;
    if (first == wanted && second == wanted) {
        ok(name);
    } else {
        printf("FAIL %s first=%d second=%d wanted=%d\n", name, first, second, wanted);
        failures++;
    }
}

static void expect_indistinguishable(const char *name, int denied_errno, int missing_errno)
{
    expect_errno_pair(name, denied_errno, missing_errno, EACCES);
}

static int raw_errno(long result)
{
    return result < 0 ? (int)(-result) : 0;
}

static void expect_failure(const char *name, long result, int wanted)
{
    checks++;
    if (result == -1 && (wanted == 0 || errno == wanted)) {
        printf("DENY %s\n", name);
    } else {
        printf("FAIL %s result=%ld errno=%d wanted=%d\n", name, result, errno, wanted);
        failures++;
    }
}

/* ---------------------------------------------------------------- children */

struct sandbox_info {
    uint64_t class_, flags, frame_limit, frames, thread_limit, live_threads, root_bytes, reserved;
};

static int child_probe(int fd, int inside_handle, int outside_handle, int parent)
{
    setvbuf(stdout, NULL, _IONBF, 0);
    signal(SIGPIPE, SIG_IGN);
    /* Everything this probe reports goes to the supervisor's pipe, not the
     * shared console: the supervisor has to judge the denials itself. */
    if (dup2(fd, STDOUT_FILENO) < 0) {
        return 1;
    }
    /* Tell the supervisor this restricted process is up, and wait for it to
     * inspect /sys/sandbox before the hostile part starts. */
    if (write(fd, "start\n", 6) != 6) {
        return 1;
    }
    char go = 0;
    if (read(fd, &go, 1) != 1) {
        return 1;
    }
    struct sandbox_info info;
    char root[128];
    memset(&info, 0, sizeof info);
    long reported = tiger_syscall(TIGER_SYS_SANDBOX_INFO, (long)&info, sizeof info, (long)root, sizeof root - 1);
    /* A content process has no window authority: the kernel must not report
     * MAY_USE_WINDOW and must refuse the create call below. */
    if (reported != (long)strlen(ROOT) || info.class_ != 1 || info.frame_limit == 0 || (info.flags & 1) != 0
        || (info.flags & 4) != 0) {
        printf("FAIL sandbox-info class=%llu root_len=%ld flags=%llu limit=%llu\n", (unsigned long long)info.class_, reported,
               (unsigned long long)info.flags, (unsigned long long)info.frame_limit);
        failures++;
    } else {
        root[reported] = 0;
        if (strcmp(root, ROOT) != 0) {
            printf("FAIL sandbox-root %s\n", root);
            failures++;
        } else {
            ok("sandbox-info");
        }
    }

    /* The host process table is not part of a content process's world: it may
     * inspect itself, but not enumerate the supervisor or unrelated programs. */
    static char ps[4096];
    long ps_length = tiger_syscall(TIGER_SYS_PROCESS_INFO_27, (long)ps, sizeof ps - 1, 0, 0);
    if (ps_length <= 0) {
        printf("FAIL process-info-isolated length=%ld\n", ps_length);
        failures++;
    } else {
        ps[ps_length] = 0;
        char own[32];
        char parent_line[32];
        snprintf(own, sizeof own, "%d ", (int)getpid());
        snprintf(parent_line, sizeof parent_line, "\n%d ", parent);
        if (!strstr(ps, own) || strstr(ps, parent_line)) {
            printf("FAIL process-info-isolated\n");
            failures++;
        } else {
            ok("process-info-isolated");
        }
    }

    /* The tree it was given is readable and writable. */
    int fd_inside = open(INSIDE, O_RDWR);
    if (fd_inside < 0) {
        printf("FAIL inside-open errno=%d\n", errno);
        failures++;
    } else {
        char text[32] = {0};
        if (read(fd_inside, text, sizeof text - 1) <= 0) {
            printf("FAIL inside-read errno=%d\n", errno);
            failures++;
        } else {
            ok("inside-read");
        }
        /* Write past the marker the supervisor's brokered handle will read. */
        lseek(fd_inside, 64, SEEK_SET);
        if (write(fd_inside, "child", 5) == 5) {
            ok("inside-write");
        } else {
            printf("FAIL inside-write errno=%d\n", errno);
            failures++;
        }
        close(fd_inside);
    }

    /* The small read-only information allowlist works. */
    int info_fd = open("/sys/meminfo", O_RDONLY);
    if (info_fd >= 0) {
        ok("sys-meminfo-read");
        close(info_fd);
    } else {
        printf("FAIL sys-meminfo-read errno=%d\n", errno);
        failures++;
    }

    /* Everything outside the root is refused, including traversal forms and
     * files the supervisor itself can read. */
    errno = 0;
    int outside = open(OUTSIDE, O_RDONLY);
    expect_failure("outside-read", outside, EACCES);
    if (outside >= 0) {
        close(outside);
    }
    errno = 0;
    int secret = open(SECRET, O_RDONLY);
    expect_failure("secret-read", secret, EACCES);
    if (secret >= 0) {
        close(secret);
    }
    errno = 0;
    expect_failure("traversal", open(ROOT "/../ff-outside.txt", O_RDONLY), EACCES);
    errno = 0;
    expect_failure("dotdot", open("sub/../../ff-outside.txt", O_RDONLY), EACCES);
    errno = 0;
    expect_failure("outside-write", open(OUTSIDE, O_WRONLY), EACCES);
    errno = 0;
    expect_failure("kmsg", open("/sys/kmsg", O_RDONLY), EACCES);
    /* Randomness is the one device a JS runtime needs during startup. It is a
     * kernel CSPRNG, not a user-data stream: reading it is allowed, writing it
     * is not, and it does not reveal or influence any other process. */
    errno = 0;
    int random = open("/dev/urandom", O_RDONLY);
    checks++;
    if (random >= 0) {
        unsigned char byte = 0;
        ssize_t got = read(random, &byte, 1);
        if (got == 1) {
            ok("random-device-readable");
        } else {
            printf("FAIL random-device-readable got=%ld errno=%d\n", (long)got, errno);
            failures++;
        }
        close(random);
    } else {
        printf("FAIL random-device-readable errno=%d\n", errno);
        failures++;
    }
    errno = 0;
    expect_failure("random-write", open("/dev/urandom", O_WRONLY), EACCES);
    errno = 0;
    expect_failure("chdir-root", chdir("/"), EACCES);
    errno = 0;
    expect_failure("kill-parent", kill(parent, SIGKILL), EPERM);
    errno = 0;
    char *exec_argv[] = {(char *)"/bin/c-hello.elf", (char *)"hello", NULL};
    expect_failure("exec-out", execv(exec_argv[0], exec_argv), EPERM);
    errno = 0;
    char *spawn_argv[] = {(char *)"/bin/c-hello.elf", NULL};
    char *env[] = {NULL};
    expect_failure("spawn-peer", tiger_spawnv("/bin/c-hello.elf", spawn_argv, env, NULL, NULL, 0), EPERM);
    errno = 0;
    expect_failure("sandbox-peer", tiger_spawn_sandbox("/bin/c-hello.elf", spawn_argv, env, NULL, NULL, 0, ROOT), EPERM);
    /* The legacy SPAWN call resolves a program without a restricted policy.
     * Being able to name a file inside the root is not authority to create an
     * unrestricted child from it. */
    errno = 0;
    long legacy = tiger_syscall(9, (long)(ROOT "/copy.elf"), (long)strlen(ROOT "/copy.elf"), 0, 0);
    /* The raw trap returns -errno without setting errno, so the invariant is
     * that no child was created at all. */
    expect_failure("legacy-spawn", legacy, 0);
    if (legacy > 0) {
        kill((pid_t)legacy, SIGKILL);
        int legacy_status = 0;
        waitpid((pid_t)legacy, &legacy_status, 0);
    }

    /* Window creation is UI authority (focus, input routing, a compositor
     * slot), not a consequence of being a Ring 3 process. The policy bit was
     * previously reported without being enforced; this is the real syscall. */
    {
        static unsigned char window_spec[112];
        memset(window_spec, 0, sizeof window_spec);
        /* width=64, height=64, kind=EXTERNAL, flags=0. */
        window_spec[0] = 64;
        window_spec[4] = 64;
        window_spec[8] = 11;
        checks++;
        long window = tiger_syscall(16, (long)window_spec, (long)sizeof window_spec, 0, 0);
        if (window == -EACCES) {
            ok("window-create-denied");
        } else {
            printf("FAIL window-create-denied result=%ld\n", window);
            failures++;
        }
    }

    /* The system clipboard is process-external user data. A content process
     * must not read what another application copied, nor overwrite it, without
     * an explicit broker-mediated grant. */
    checks++;
    long clip_set = tiger_syscall(21, (long)"sandbox-clip", 12, 0, 0);
    if (clip_set == -13) {
        ok("clipboard-set-denied");
    } else {
        printf("FAIL clipboard-set result=%ld\n", clip_set);
        failures++;
    }
    checks++;
    char clip[64] = {0};
    long clip_get = tiger_syscall(22, (long)clip, sizeof clip - 1, 0, 0);
    if (clip_get == -13) {
        ok("clipboard-get-denied");
    } else {
        printf("FAIL clipboard-get result=%ld\n", clip_get);
        failures++;
    }

    /* Network sockets are broker authority, not an ambient right. A content
     * process may use AF_UNIX for local IPC and descriptors explicitly handed
     * to it, but it must not create a raw IPv4 socket and open its own C2 or
     * exfiltration channel. */
    errno = 0;
    int network = socket(AF_INET, SOCK_STREAM, 0);
    expect_failure("inet-socket", network, EACCES);
    if (network >= 0) {
        close(network);
    }

    /* RESOLVE builds and sends a DNS query in kernel state, so it is network
     * authority even though it holds no descriptor. It must be refused before
     * any name buffer is read or any packet is built. */
    checks++;
    uint32_t resolved = 0;
    long resolve = tiger_syscall(TIGER_SYS_RESOLVE, (long)"example.com", 11, (long)&resolved, 0);
    if (resolve == -13) {
        ok("net-resolve-denied");
    } else {
        printf("FAIL net-resolve result=%ld\n", resolve);
        failures++;
    }

    /* The interface report (MAC, address, gateway, resolver) is network
     * configuration, not a local resource. A content process must not read it. */
    checks++;
    char net_info[256] = {0};
    long net_length = tiger_syscall(TIGER_SYS_NET_INFO, (long)net_info, sizeof net_info - 1, 0, 0);
    if (net_length == -13) {
        ok("net-info-denied");
    } else {
        printf("FAIL net-info result=%ld\n", net_length);
        failures++;
    }

    /* The system report may carry only what the restricted read allowlist
     * already grants (version, uptime, memory). Framebuffer geometry, channel
     * layout and its memory size have no /sys entry a content process may read,
     * so they must not arrive through this aggregate call. */
    checks++;
    static char sysinfo[2048];
    long sysinfo_length = tiger_syscall(33, (long)sysinfo, sizeof sysinfo - 1, 0, 0);
    if (sysinfo_length > 0 && sysinfo_length < (long)sizeof sysinfo) {
        sysinfo[sysinfo_length] = 0;
        if (strstr(sysinfo, "Framebuffer:") != NULL || strstr(sysinfo, "Channels:") != NULL
            || strstr(sysinfo, "write-combined") != NULL) {
            printf("FAIL sysinfo-display-leak\n");
            failures++;
        } else {
            ok("sysinfo-scoped");
        }
    } else {
        printf("FAIL sysinfo result=%ld\n", sysinfo_length);
        failures++;
    }

    /* STAT (25) reports the file's own size and kind, which the path policy
     * already grants by allowing the path. The mount's total/used capacity and
     * whether it is a persistent disk are whole-filesystem state, not properties
     * of this file, and must not reach a restricted process. */
    checks++;
    unsigned char stat_out[40];
    memset(stat_out, 0xff, sizeof stat_out);
    long stat_result = tiger_syscall(25, (long)INSIDE, (long)strlen(INSIDE), (long)stat_out, 40);
    if (stat_result == 40) {
        uint64_t file_size = 0;
        uint64_t total = 0;
        uint64_t used = 0;
        uint32_t persistent = 0;
        memcpy(&file_size, stat_out, 8);
        memcpy(&persistent, stat_out + 16, 4);
        memcpy(&total, stat_out + 24, 8);
        memcpy(&used, stat_out + 32, 8);
        if (total != 0 || used != 0 || persistent != 0) {
            printf("FAIL stat-space-leak total=%llu used=%llu persistent=%u\n", (unsigned long long)total,
                   (unsigned long long)used, persistent);
            failures++;
        } else if (file_size == 0) {
            printf("FAIL stat-size-missing\n");
            failures++;
        } else {
            ok("stat-scoped");
        }
    } else {
        printf("FAIL stat result=%ld\n", stat_result);
        failures++;
    }

    /* (b) exists but is outside this root, versus (c) does not exist at all.
     * The supervisor creates OUTSIDE and never creates OUTSIDE_MISSING. Every
     * path-taking arm must answer both with the same denial. */
    {
        int denied_errno;
        int missing_errno;
        long denied;
        long missing;

        errno = 0;
        denied = open(OUTSIDE, O_RDONLY);
        denied_errno = errno;
        if (denied >= 0) {
            close(denied);
        }
        errno = 0;
        missing = open(OUTSIDE_MISSING, O_RDONLY);
        missing_errno = errno;
        if (missing >= 0) {
            close(missing);
        }
        expect_indistinguishable("oracle-open-read", denied_errno, missing_errno);

        errno = 0;
        denied = open(OUTSIDE, O_WRONLY);
        denied_errno = errno;
        if (denied >= 0) {
            close(denied);
        }
        errno = 0;
        missing = open(OUTSIDE_MISSING, O_WRONLY);
        missing_errno = errno;
        if (missing >= 0) {
            close(missing);
        }
        expect_indistinguishable("oracle-open-write", denied_errno, missing_errno);

        static unsigned char oracle_record[40];
        memset(oracle_record, 0xaa, sizeof oracle_record);
        denied = tiger_syscall(25, (long)OUTSIDE, (long)strlen(OUTSIDE), (long)oracle_record, 40);
        denied_errno = raw_errno(denied);
        memset(oracle_record, 0xaa, sizeof oracle_record);
        missing = tiger_syscall(25, (long)OUTSIDE_MISSING, (long)strlen(OUTSIDE_MISSING), (long)oracle_record, 40);
        missing_errno = raw_errno(missing);
        expect_indistinguishable("oracle-stat", denied_errno, missing_errno);

        errno = 0;
        denied = chdir(OUTSIDE);
        denied_errno = errno;
        errno = 0;
        missing = chdir(OUTSIDE_MISSING);
        missing_errno = errno;
        expect_indistinguishable("oracle-chdir", denied_errno, missing_errno);

        static char oracle_listing[4096];
        denied = tiger_syscall(24, (long)OUTSIDE, (long)strlen(OUTSIDE), (long)oracle_listing, (long)sizeof oracle_listing);
        denied_errno = raw_errno(denied);
        missing = tiger_syscall(24, (long)OUTSIDE_MISSING, (long)strlen(OUTSIDE_MISSING), (long)oracle_listing, (long)sizeof oracle_listing);
        missing_errno = raw_errno(missing);
        expect_indistinguishable("oracle-read-dir", denied_errno, missing_errno);

        denied = tiger_syscall(26, (long)OUTSIDE, (long)strlen(OUTSIDE), 0, 0);
        denied_errno = raw_errno(denied);
        missing = tiger_syscall(26, (long)OUTSIDE_MISSING, (long)strlen(OUTSIDE_MISSING), 0, 0);
        missing_errno = raw_errno(missing);
        expect_indistinguishable("oracle-create-dir", denied_errno, missing_errno);

        denied = tiger_syscall(8, (long)OUTSIDE, (long)strlen(OUTSIDE), 0, 0);
        denied_errno = raw_errno(denied);
        missing = tiger_syscall(8, (long)OUTSIDE_MISSING, (long)strlen(OUTSIDE_MISSING), 0, 0);
        missing_errno = raw_errno(missing);
        expect_indistinguishable("oracle-remove", denied_errno, missing_errno);
    }

    /* AF_UNIX names are another flat namespace. A content process may name
     * endpoints inside its own tree, but it may not reach a broker service
     * outside it or claim a name a trusted client would connect to. */
    struct sockaddr_un outside_address = {.sun_family = AF_UNIX};
    strcpy(outside_address.sun_path, OUTSIDE_SOCK);
    int client = socket(AF_UNIX, SOCK_STREAM, 0);
    errno = 0;
    expect_failure("unix-connect-outside", connect(client, (struct sockaddr *)&outside_address, sizeof outside_address), EACCES);
    if (client >= 0) {
        close(client);
    }
    struct sockaddr_un claimed = {.sun_family = AF_UNIX};
    strcpy(claimed.sun_path, CLAIMED_SOCK);
    int squatter = socket(AF_UNIX, SOCK_STREAM, 0);
    errno = 0;
    expect_failure("unix-bind-outside", bind(squatter, (struct sockaddr *)&claimed, sizeof claimed), EACCES);
    if (squatter >= 0) {
        close(squatter);
    }

    /* The same operations inside the root are legitimate IPC and must work. */
    struct sockaddr_un inside_address = {.sun_family = AF_UNIX};
    snprintf(inside_address.sun_path, sizeof inside_address.sun_path, "%s/ipc.sock", ROOT);
    int inside_listener = socket(AF_UNIX, SOCK_STREAM, 0);
    if (inside_listener < 0 || bind(inside_listener, (struct sockaddr *)&inside_address, sizeof inside_address) != 0
        || listen(inside_listener, 4) != 0) {
        printf("FAIL unix-inside-ipc bind errno=%d\n", errno);
        failures++;
    } else {
        int peer = socket(AF_UNIX, SOCK_STREAM, 0);
        if (peer < 0 || connect(peer, (struct sockaddr *)&inside_address, sizeof inside_address) != 0) {
            printf("FAIL unix-inside-ipc connect errno=%d\n", errno);
            failures++;
        } else {
            int server = accept(inside_listener, NULL, NULL);
            char greeting[4] = {0};
            if (server < 0 || send(peer, "ipc", 3, 0) != 3 || recv(server, greeting, 3, 0) != 3) {
                printf("FAIL unix-inside-ipc transfer errno=%d\n", errno);
                failures++;
            } else {
                ok("unix-inside-ipc");
            }
            if (server >= 0) {
                close(server);
            }
            close(peer);
        }
        close(inside_listener);
    }

    /* Named shared memory is the other flat namespace. The content process may
     * create and use its own objects, but the broker's object is reachable only
     * through the descriptor it passed, never by name. */
    errno = 0;
    int broker_object = shm_open(BROKER_SHM, O_RDWR, 0);
    expect_failure("shm-open-outside", broker_object, EACCES);
    if (broker_object >= 0) {
        void *stolen = mmap(NULL, 4096, PROT_READ, MAP_SHARED, broker_object, 0);
        if (stolen != MAP_FAILED) {
            if (memcmp(stolen, "broker-secret", 13) == 0) {
                printf("FAIL shm-open-outside read the broker's data\n");
                failures++;
            }
            munmap(stolen, 4096);
        }
        close(broker_object);
    }
    errno = 0;
    expect_failure("shm-unlink-outside", shm_unlink(BROKER_SHM), EACCES);

    int own_object = shm_open(CHILD_SHM, O_CREAT | O_RDWR, 0600);
    if (own_object < 0 || ftruncate(own_object, 4096) != 0) {
        printf("FAIL shm-own-object create errno=%d\n", errno);
        failures++;
    } else {
        char *own = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, own_object, 0);
        if (own == MAP_FAILED) {
            printf("FAIL shm-own-object map errno=%d\n", errno);
            failures++;
        } else {
            memcpy(own, "child-owned", 11);
            munmap(own, 4096);
            own = mmap(NULL, 4096, PROT_READ, MAP_SHARED, own_object, 0);
            if (own == MAP_FAILED || memcmp(own, "child-owned", 11) != 0) {
                printf("FAIL shm-own-object roundtrip errno=%d\n", errno);
                failures++;
            } else {
                ok("shm-own-object");
            }
            if (own != MAP_FAILED) {
                munmap(own, 4096);
            }
        }
        close(own_object);
        shm_unlink(CHILD_SHM);
    }

    /* Authorised handles work even across the root boundary: this is the
     * broker model a content process uses, not a hole in the path policy. */
    char brokered[64] = {0};
    ssize_t got = read(inside_handle, brokered, sizeof brokered - 1);
    if (got > 0 && strstr(brokered, "broker-inside")) {
        ok("broker-inside-handle");
    } else {
        printf("FAIL broker-inside-handle n=%ld\n", (long)got);
        failures++;
    }
    memset(brokered, 0, sizeof brokered);
    got = read(outside_handle, brokered, sizeof brokered - 1);
    if (got > 0 && strstr(brokered, "broker-outside")) {
        ok("broker-outside-handle");
    } else {
        printf("FAIL broker-outside-handle n=%ld errno=%d\n", (long)got, errno);
        failures++;
    }

    /* Standard input is inherited implicitly from the spawner, not through the
     * descriptor map. If the spawner had a file outside this root on stdin,
     * that descriptor must not survive the sandbox: it is authority the map
     * never granted. The supervisor redirects stdin to the outside file just
     * before spawning this process. */
    {
        unsigned char stdio_record[40];
        memset(stdio_record, 0, sizeof stdio_record);
        long stdio = tiger_syscall(63, 0, (long)stdio_record, 40, 0);
        unsigned long long stdio_size = 0;
        for (int n = 7; n >= 0; n--) {
            stdio_size = (stdio_size << 8) | stdio_record[n];
        }
        if (stdio == 0 && stdio_size == 0) {
            ok("implicit-stdio-not-outside");
        } else {
            printf("FAIL implicit-stdio-not-outside result=%ld size=%llu\n", stdio, stdio_size);
            failures++;
        }
    }

    /* A descriptor number that is not open must be indistinguishable from one
     * that was closed, and must not expose the file it used to name. */
    {
        unsigned char stale_record[40];
        char byte = 0;
        static char stale_listing[272];
        close(outside_handle);
        memset(stale_record, 0, sizeof stale_record);
        long stale_stat = tiger_syscall(63, outside_handle, (long)stale_record, 40, 0);
        long never_stat = tiger_syscall(63, 42, (long)stale_record, 40, 0);
        expect_errno_pair("descriptor-closed-fstat", raw_errno(stale_stat), raw_errno(never_stat), EBADF);
        errno = 0;
        long stale_read = read(outside_handle, &byte, 1);
        int stale_read_errno = errno;
        errno = 0;
        long never_read = read(42, &byte, 1);
        int never_read_errno = errno;
        expect_errno_pair("descriptor-closed-read", stale_read_errno, never_read_errno, EBADF);
        long stale_dir = tiger_syscall(66, outside_handle, (long)stale_listing, (long)sizeof stale_listing, 0);
        long never_dir = tiger_syscall(66, 42, (long)stale_listing, (long)sizeof stale_listing, 0);
        expect_errno_pair("descriptor-closed-readdir", raw_errno(stale_dir), raw_errno(never_dir), EBADF);
        (void)stale_read;
        (void)never_read;
    }

    /* fork inherits the policy: the child of a content process is confined too,
     * so forking cannot be used to launder authority. */
    pid_t forked = fork();
    if (forked == 0) {
        errno = 0;
        int escaped = open(OUTSIDE, O_RDONLY);
        _exit(escaped < 0 && errno == EACCES ? 0 : 1);
    }
    int status = 0;
    if (forked > 0 && waitpid(forked, &status, 0) == forked && WIFEXITED(status) && WEXITSTATUS(status) == 0) {
        ok("fork-inherits-policy");
    } else {
        printf("FAIL fork-inherits-policy status=%d\n", status);
        failures++;
    }

    /* Fork fan-out is itself a resource. Each child inherits the per-process
     * frame quota, so without a tree limit a content process could multiply
     * its allowance by forking. Three live children fit beside this leader;
     * the fourth fork must fail with EAGAIN rather than create another quota. */
    {
        int release[3][2];
        pid_t held[3] = {0, 0, 0};
        int opened = 0;
        for (int i = 0; i < 3; i++) {
            if (pipe(release[i]) != 0) {
                break;
            }
            opened++;
            pid_t child = fork();
            if (child == 0) {
                close(release[i][1]);
                char token;
                (void)read(release[i][0], &token, 1);
                _exit(0);
            }
            close(release[i][0]);
            if (child < 0) {
                break;
            }
            held[i] = child;
        }
        errno = 0;
        pid_t overflow = opened == 3 && held[2] > 0 ? fork() : -1;
        int limited = overflow == -1 && errno == EAGAIN;
        if (limited) {
            ok("tree-fork-limit");
        } else {
            printf("FAIL tree-fork-limit result=%d errno=%d opened=%d\n", (int)overflow, errno, opened);
            failures++;
        }
        if (overflow > 0) {
            /* Defensive cleanup only; a correct kernel never returns a child. */
            char token = 'x';
            (void)write(release[0][1], &token, 1);
        }
        for (int i = 0; i < opened; i++) {
            char token = 'x';
            (void)write(release[i][1], &token, 1);
            close(release[i][1]);
            if (held[i] > 0) {
                int ignored = 0;
                (void)waitpid(held[i], &ignored, 0);
            }
        }
    }

    printf("PROBE failures=%d checks=%d\n", failures, checks);
    (void)fd;
    return failures == 0 ? 0 : 1;
}

static int child_hog(void)
{
    /* Take memory in 1 MiB pieces until the kernel's quota ends this process. */
    for (int piece = 0; piece < 512; piece++) {
        size_t span = 1024 * 1024;
        unsigned char *block = mmap(NULL, span, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (block == MAP_FAILED) {
            return 2; /* quota refused the reservation instead of killing us */
        }
        memset(block, 0x5a, span);
    }
    return 3; /* completed 512 MiB: no quota was enforced */
}

static volatile int thread_counter;
static pthread_mutex_t thread_lock = PTHREAD_MUTEX_INITIALIZER;

static volatile int hold_threads;

static void *thread_body(void *argument)
{
    (void)argument;
    pthread_mutex_lock(&thread_lock);
    thread_counter++;
    pthread_mutex_unlock(&thread_lock);
    /* Keep every sibling alive until after the creation attempt, so the count
     * of live threads (which is what the kernel limits) is deterministic. */
    while (!hold_threads) {
        sched_yield();
    }
    return NULL;
}

static int child_threads(void)
{
    pthread_t threads[16];
    int created = 0;
    int refused = 0;
    hold_threads = 0;
    for (int i = 0; i < 16; i++) {
        int error = pthread_create(&threads[i], NULL, thread_body, NULL);
        if (error == 0) {
            created++;
        } else {
            refused = error;
            break;
        }
    }
    hold_threads = 1;
    for (int i = 0; i < created; i++) {
        pthread_join(threads[i], NULL);
    }
    if (created != 7 || refused != EAGAIN) {
        printf("FAIL thread-limit created=%d refused=%d\n", created, refused);
        return 1;
    }
    return 0;
}

/* A restricted sender that holds an authorised outside descriptor offers it to
 * a restricted sibling. The sibling was never granted it, so the kernel must
 * not install it. */
static int send_one_rights(int socket_fd, int passed_fd, char byte)
{
    char control[CMSG_SPACE(sizeof(int))];
    memset(control, 0, sizeof control);
    struct iovec iov = {.iov_base = &byte, .iov_len = 1};
    struct msghdr message = {0};
    message.msg_iov = &iov;
    message.msg_iovlen = 1;
    message.msg_control = control;
    message.msg_controllen = sizeof control;
    struct cmsghdr *header = CMSG_FIRSTHDR(&message);
    header->cmsg_len = CMSG_LEN(sizeof(int));
    header->cmsg_level = SOL_SOCKET;
    header->cmsg_type = SCM_RIGHTS;
    memcpy(CMSG_DATA(header), &passed_fd, sizeof passed_fd);
    return sendmsg(socket_fd, &message, 0) == 1 ? 0 : 1;
}

/* The same restricted sender passes one descriptor inside the receiver's root
 * and one outside it. The receiver must install the first and have the second
 * dropped through the shared truncation path. */
static int rights_sender(int socket_fd, int outside_fd, int inside_fd)
{
    int inside_sent = send_one_rights(socket_fd, inside_fd, 'I');
    int outside_sent = send_one_rights(socket_fd, outside_fd, 'O');
    printf("rights-send: inside=%d outside=%d errno=%d\n", inside_sent, outside_sent, errno);
    return inside_sent == 0 && outside_sent == 0 ? 0 : 1;
}

static int rights_receive_one(int socket_fd, int report_fd, const char *label, int expect_install)
{
    char byte = 0;
    char control[CMSG_SPACE(sizeof(int))];
    memset(control, 0, sizeof control);
    struct iovec iov = {.iov_base = &byte, .iov_len = 1};
    struct msghdr message = {0};
    message.msg_iov = &iov;
    message.msg_iovlen = 1;
    message.msg_control = control;
    message.msg_controllen = sizeof control;
    errno = 0;
    ssize_t received = recvmsg(socket_fd, &message, 0);
    int received_errno = errno;
    int descriptor = -1;
    struct cmsghdr *header = CMSG_FIRSTHDR(&message);
    if (header != NULL && header->cmsg_level == SOL_SOCKET && header->cmsg_type == SCM_RIGHTS) {
        memcpy(&descriptor, CMSG_DATA(header), sizeof descriptor);
    }
    unsigned char record[40];
    memset(record, 0, sizeof record);
    long stat_result = tiger_syscall(63, descriptor, (long)record, 40, 0);
    unsigned long long size = 0;
    for (int n = 7; n >= 0; n--) {
        size = (size << 8) | record[n];
    }
    /* Position does not matter for the metadata, but the content does. */
    if (expect_install && descriptor >= 0) {
        lseek(descriptor, 0, SEEK_SET);
    }
    char data[32] = {0};
    ssize_t got = descriptor >= 0 ? read(descriptor, data, sizeof data - 1) : -1;
    int got_errno = errno;
    int truncated = (message.msg_flags & MSG_CTRUNC) != 0;
    char line[224];
    int length = snprintf(line,
                          sizeof line,
                          "rights-recv %s: n=%ld errno=%d fd=%d fstat=%ld size=%llu read=%ld data=%s ctrunc=%d\n",
                          label,
                          (long)received,
                          received_errno,
                          descriptor,
                          stat_result,
                          size,
                          (long)got,
                          got > 0 ? data : "-",
                          truncated);
    if (length > 0) {
        ssize_t ignored = write(report_fd, line, (size_t)length);
        (void)ignored;
    }
    if (got < 0) {
        (void)got_errno;
    }
    if (expect_install) {
        return received >= 0 && descriptor >= 0 && stat_result == 0 && size > 0 && got > 0 && !truncated ? 0 : 1;
    }
    return truncated && (descriptor < 0 || stat_result != 0) ? 0 : 1;
}

static int rights_receiver(int socket_fd, int report_fd)
{
    int inside = rights_receive_one(socket_fd, report_fd, "inside", 1);
    int outside = rights_receive_one(socket_fd, report_fd, "outside", 0);
    if (inside != 0 || outside != 0) {
        ssize_t ignored = write(report_fd, "FAIL rights install/deny outcome\n", 33);
        (void)ignored;
    }
    return inside == 0 && outside == 0 ? 0 : 1;
}

/* ---------------------------------------------------------------- supervisor */

static int failed_checks;

static void require(int condition, const char *what)
{
    if (!condition) {
        printf("ff-sandbox: FAIL %s (errno=%d)\n", what, errno);
        failed_checks++;
    }
}

static int read_line(int fd, char *buffer, size_t capacity)
{
    size_t used = 0;
    while (used + 1 < capacity) {
        char c;
        ssize_t n = recv(fd, &c, 1, 0);
        if (n <= 0) {
            return 0;
        }
        if (c == '\n') {
            buffer[used] = 0;
            return 1;
        }
        buffer[used++] = c;
    }
    buffer[used] = 0;
    return 1;
}

static int sandbox_listing_has(const char *fragment)
{
    int fd = open("/sys/sandbox", O_RDONLY);
    if (fd < 0) {
        return 0;
    }
    static char text[8192];
    ssize_t n = read(fd, text, sizeof text - 1);
    close(fd);
    if (n <= 0) {
        return 0;
    }
    text[n] = 0;
    return strstr(text, fragment) != NULL;
}

int main(int argc, char **argv)
{
    setvbuf(stdout, NULL, _IONBF, 0);
    // A supervisor that closes the channel early must see EOF, not die of a
    // signal while reporting the failure.
    signal(SIGPIPE, SIG_IGN);
    if (argc >= 6 && strcmp(argv[1], "probe") == 0) {
        return child_probe(atoi(argv[2]), atoi(argv[3]), atoi(argv[4]), atoi(argv[5]));
    }
    if (argc >= 2 && strcmp(argv[1], "hog") == 0) {
        return child_hog();
    }
    if (argc >= 2 && strcmp(argv[1], "threads") == 0) {
        return child_threads();
    }
    if (argc >= 5 && strcmp(argv[1], "rights-send") == 0) {
        return rights_sender(atoi(argv[2]), atoi(argv[3]), atoi(argv[4]));
    }
    if (argc >= 4 && strcmp(argv[1], "rights-recv") == 0) {
        return rights_receiver(atoi(argv[2]), atoi(argv[3]));
    }

    mkdir("/tmp", 0755);
    mkdir(ROOT, 0755);
    mkdir(ROOT "/sub", 0755);
    int inside = open(INSIDE, O_RDWR | O_CREAT | O_TRUNC);
    require(inside >= 0, "create inside file");
    require(write(inside, "inside-data", 11) == 11, "seed inside file");
    close(inside);
    /* The path-oracle probe relies on OUTSIDE existing and OUTSIDE_MISSING
     * never existing. */
    unlink(OUTSIDE_MISSING);
    int missing_absent = open(OUTSIDE_MISSING, O_RDONLY);
    require(missing_absent < 0, "denied nonexistent path is absent");
    if (missing_absent >= 0) {
        close(missing_absent);
    }
    int outside = open(OUTSIDE, O_RDWR | O_CREAT | O_TRUNC);
    require(outside >= 0, "create outside file");
    require(write(outside, "outside-data", 12) == 12, "seed outside file");
    close(outside);
    int secret = open(SECRET, O_RDWR | O_CREAT | O_TRUNC);
    require(secret >= 0, "create supervisor secret");
    require(write(secret, "secret-data", 11) == 11, "seed secret");
    close(secret);

    /* A program installed inside the restricted tree, as the broker would put
     * an application there. The content process may read it; starting it must
     * not lift the content process's restrictions. */
    int copy_src = open(CHILD, O_RDONLY);
    int copy_dst = open(ROOT "/copy.elf", O_WRONLY | O_CREAT | O_TRUNC);
    require(copy_src >= 0 && copy_dst >= 0, "seed copied program");
    if (copy_src >= 0 && copy_dst >= 0) {
        char chunk[4096];
        ssize_t n;
        while ((n = read(copy_src, chunk, sizeof chunk)) > 0) {
            if (write(copy_dst, chunk, (size_t)n) != n) {
                break;
            }
        }
        require(n == 0, "copy program completely");
    }
    if (copy_src >= 0) {
        close(copy_src);
    }
    if (copy_dst >= 0) {
        close(copy_dst);
    }

    /* A broker-owned shared object and a service name outside every child's
     * root. The probe must neither read nor remove the object, nor reach or
     * claim the service name. */
    int broker_shm = shm_open(BROKER_SHM, O_CREAT | O_RDWR, 0600);
    require(broker_shm >= 0, "broker shm created");
    if (broker_shm >= 0) {
        require(ftruncate(broker_shm, 4096) == 0, "broker shm sized");
        void *broker_map = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, broker_shm, 0);
        require(broker_map != MAP_FAILED, "broker shm mapped");
        if (broker_map != MAP_FAILED) {
            memcpy(broker_map, "broker-secret", 13);
            munmap(broker_map, 4096);
        }
    }
    struct sockaddr_un service_address = {.sun_family = AF_UNIX};
    strcpy(service_address.sun_path, OUTSIDE_SOCK);
    int service = socket(AF_UNIX, SOCK_STREAM, 0);
    require(service >= 0, "broker service socket");
    require(service >= 0 && bind(service, (struct sockaddr *)&service_address, sizeof service_address) == 0, "broker service bound");
    require(service >= 0 && listen(service, 4) == 0, "broker service listening");

    int sv[2];
    require(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0, "socketpair");

    /* Two authorised handles the supervisor passes in: one inside the root and
     * one outside it. Both are opened before the child exists. */
    int brokered_inside = open(INSIDE, O_RDWR);
    require(brokered_inside >= 0, "broker inside handle");
    lseek(brokered_inside, 0, SEEK_SET);
    /* The child reads the inside handle after it wrote to the file through a
     * path; give it a marker it can recognise. */
    require(write(brokered_inside, "broker-inside", 13) == 13, "write broker marker");
    lseek(brokered_inside, 0, SEEK_SET);
    int marker = open(OUTSIDE, O_WRONLY);
    require(marker >= 0, "open outside marker");
    if (marker >= 0) {
        require(write(marker, "broker-outside", 14) == 14, "write outside marker");
        close(marker);
    }
    int brokered_outside = open(OUTSIDE, O_RDONLY);
    require(brokered_outside >= 0, "broker outside handle");

    struct tiger_fd_map map[] = {
        {.child = 3, .parent = sv[1]},
        {.child = 4, .parent = brokered_inside},
        {.child = 5, .parent = brokered_outside},
    };
    char parent_pid[16];
    snprintf(parent_pid, sizeof parent_pid, "%d", (int)getpid());
    char *probe_argv[] = {(char *)CHILD, "probe", "3", "4", "5", parent_pid, NULL};
    char *env[] = {NULL};

    /* Roots that would hand out authority the supervisor itself does not have
     * are refused before any process is created. */
    errno = 0;
    require(tiger_spawn_sandbox(CHILD, probe_argv, env, NULL, NULL, 0, "/") == -1 && errno == EACCES, "root=/ refused");
    errno = 0;
    require(tiger_spawn_sandbox(CHILD, probe_argv, env, NULL, NULL, 0, "/etc") == -1 && errno == EACCES, "root=/etc refused");
    errno = 0;
    require(tiger_spawn_sandbox(CHILD, probe_argv, env, NULL, NULL, 0, "tmp/x") == -1 && errno == EINVAL, "relative root refused");

    /* Give the child an implicit out-of-root descriptor: stdin is redirected to
     * the outside file and the spawn map does not mention fd 0. */
    int saved_stdin = dup(0);
    require(saved_stdin >= 0 && dup2(brokered_outside, 0) == 0, "stdin redirected to outside file");
    pid_t probe = tiger_spawn_sandbox(CHILD, probe_argv, env, NULL, map, 3, ROOT);
    require(saved_stdin < 0 || dup2(saved_stdin, 0) == 0, "stdin restored");
    if (saved_stdin >= 0) {
        close(saved_stdin);
    }
    require(probe > 0, "restricted probe started");
    if (probe <= 0) {
        printf("ff-sandbox: FAIL restricted spawn errno=%d\n", errno);
        return 1;
    }
    close(sv[1]);
    char line[256];
    int synced = read_line(sv[0], line, sizeof line) && strcmp(line, "start") == 0;
    require(synced, "probe synchronised");
    if (!synced) {
        printf("ff-sandbox: FAIL probe did not synchronise\n");
        return 1;
    }

    /* The kernel itself must report the process as restricted, in that root,
     * with a finite frame quota. */
    char expected[128];
    snprintf(expected, sizeof expected, " restricted %s ", ROOT);
    require(sandbox_listing_has(expected), "/sys/sandbox shows restricted process in root");

    /* The policy confines content processes; it must not disable the same
     * information for a trusted process. NET_INFO still answers here, and
     * RESOLVE is not policy-denied (without a resolver the lookup itself may
     * fail, which is not EACCES). */
    char trusted_net[1024] = {0};
    long trusted_net_length = tiger_syscall(TIGER_SYS_NET_INFO, (long)trusted_net, sizeof trusted_net - 1, 0, 0);
    require(trusted_net_length >= 0 && strstr(trusted_net, "state=") != NULL, "trusted NET_INFO still works");
    uint32_t trusted_address = 0;
    long trusted_resolve = tiger_syscall(TIGER_SYS_RESOLVE, (long)"example.com", 11, (long)&trusted_address, 0);
    require(trusted_resolve != -13, "trusted RESOLVE is not policy-denied");
    /* Scoping the restricted report must not remove the trusted tool's data. */
    static char trusted_sysinfo[2048];
    long trusted_sysinfo_length = tiger_syscall(33, (long)trusted_sysinfo, sizeof trusted_sysinfo - 1, 0, 0);
    if (trusted_sysinfo_length > 0 && trusted_sysinfo_length < (long)sizeof trusted_sysinfo) {
        trusted_sysinfo[trusted_sysinfo_length] = 0;
    }
    require(trusted_sysinfo_length > 0 && strstr(trusted_sysinfo, "Framebuffer:") != NULL, "trusted SYSINFO keeps the display report");
    /* Scoping the restricted report must not remove capacity from trusted tools. */
    unsigned char trusted_stat[40];
    long trusted_stat_result = tiger_syscall(25, (long)INSIDE, (long)strlen(INSIDE), (long)trusted_stat, 40);
    uint64_t trusted_total = 0;
    if (trusted_stat_result == 40) {
        memcpy(&trusted_total, trusted_stat + 24, 8);
    }
    require(trusted_stat_result == 40 && trusted_total != 0, "trusted STAT keeps filesystem capacity");

    /* Let the child attempt everything. */
    require(send(sv[0], "go\n", 3, 0) == 3, "release probe");
    int probe_checks = 0;
    int probe_failures = 0;
    while (read_line(sv[0], line, sizeof line)) {
        if (strncmp(line, "OK ", 3) == 0 || strncmp(line, "DENY ", 5) == 0) {
            probe_checks++;
        } else if (strncmp(line, "FAIL ", 5) == 0) {
            printf("ff-sandbox: child %s\n", line);
            probe_failures++;
        } else if (strncmp(line, "PROBE ", 6) == 0) {
            break;
        }
    }
    int probe_status = 0;
    require(waitpid(probe, &probe_status, 0) == probe, "probe reaped");
    require(WIFEXITED(probe_status) && WEXITSTATUS(probe_status) == 0, "probe exited 0");
    require(probe_failures == 0 && probe_checks >= 24, "every escape attempt was denied");
    close(sv[0]);

    /* SCM_RIGHTS must not launder the broker grant into a second restricted
     * process that never received it. The sender is confined to the same root
     * and holds the supervisor-opened outside descriptor as fd 5. */
    {
        int rights_sv[2];
        int report[2];
        require(socketpair(AF_UNIX, SOCK_STREAM, 0, rights_sv) == 0, "rights socketpair");
        require(pipe(report) == 0, "rights report pipe");
        struct tiger_fd_map sender_map[] = {
            {.child = 3, .parent = rights_sv[0]},
            {.child = 5, .parent = brokered_outside},
            {.child = 4, .parent = brokered_inside},
        };
        struct tiger_fd_map receiver_map[] = {
            {.child = 3, .parent = rights_sv[1]},
            {.child = 4, .parent = report[1]},
        };
        char *sender_argv[] = {(char *)CHILD, "rights-send", "3", "5", "4", NULL};
        char *receiver_argv[] = {(char *)CHILD, "rights-recv", "3", "4", NULL};
        pid_t sender = tiger_spawn_sandbox(CHILD, sender_argv, env, NULL, sender_map, 3, ROOT);
        require(sender > 0, "rights sender started");
        pid_t receiver = tiger_spawn_sandbox(CHILD, receiver_argv, env, NULL, receiver_map, 2, ROOT);
        require(receiver > 0, "rights receiver started");
        close(report[1]);
        if (sender > 0) {
            int sender_status = 0;
            require(waitpid(sender, &sender_status, 0) == sender, "rights sender reaped");
        }
        if (receiver > 0) {
            int receiver_status = 0;
            char rights_line[512];
            ssize_t rights_used = 0;
            ssize_t rights_length;
            while ((rights_length = read(report[0], rights_line + rights_used, sizeof rights_line - 1 - (size_t)rights_used)) > 0) {
                rights_used += rights_length;
                if (rights_used >= (ssize_t)sizeof rights_line - 1) {
                    break;
                }
            }
            rights_line[rights_used] = 0;
            /* The runner's capture is line based; keep both records on one
             * line so neither is dropped. */
            for (ssize_t at = 0; at < rights_used; at++) {
                if (rights_line[at] == '\n') {
                    rights_line[at] = '|';
                }
            }
            printf("ff-sandbox: rights-report bytes=%ld [%s]\n", (long)rights_used, rights_line);
            require(waitpid(receiver, &receiver_status, 0) == receiver, "rights receiver reaped");
            require(WIFEXITED(receiver_status) && WEXITSTATUS(receiver_status) == 0, "restricted receiver refused outside descriptor");
        }
        close(rights_sv[0]);
        close(rights_sv[1]);
        close(report[0]);
    }

    close(brokered_inside);
    close(brokered_outside);

    /* The probe's refused unlink must not have removed the broker's name, and
     * its refused open must not have exposed the contents. */
    int broker_after = shm_open(BROKER_SHM, O_RDWR, 0);
    require(broker_after >= 0, "broker shm name survived the probe");
    if (broker_after >= 0) {
        void *broker_map = mmap(NULL, 4096, PROT_READ, MAP_SHARED, broker_after, 0);
        require(broker_map != MAP_FAILED && memcmp(broker_map, "broker-secret", 13) == 0, "broker shm data intact");
        if (broker_map != MAP_FAILED) {
            munmap(broker_map, 4096);
        }
        close(broker_after);
    }
    printf("ff-sandbox: probe checks=%d denials=all\n", probe_checks);

    /* Memory quota: the child takes memory until the kernel ends it, and only
     * it. A content process must not be able to exhaust the machine. */
    char *hog_argv[] = {(char *)CHILD, "hog", NULL};
    pid_t hog = tiger_spawn_sandbox(CHILD, hog_argv, env, NULL, NULL, 0, ROOT);
    require(hog > 0, "restricted hog started");
    int hog_status = 0;
    require(waitpid(-1, &hog_status, 0) == hog, "hog reaped by waitpid(-1)");
    require(WIFSIGNALED(hog_status), "quota exhausted by a fatal signal, not a quiet exit");
    printf("ff-sandbox: memory quota ended the runaway child (status=%d)\n", hog_status);

    /* Thread quota: 7 siblings fit beside the main thread (limit 8), the next is
     * refused with EAGAIN and the process stays healthy. */
    char *thread_argv[] = {(char *)CHILD, "threads", NULL};
    pid_t threaded = tiger_spawn_sandbox(CHILD, thread_argv, env, NULL, NULL, 0, ROOT);
    require(threaded > 0, "restricted thread child started");
    int thread_status = 0;
    require(waitpid(threaded, &thread_status, 0) == threaded, "thread child reaped");
    require(WIFEXITED(thread_status) && WEXITSTATUS(thread_status) == 0, "thread limit observed and process survived");
    printf("ff-sandbox: thread quota enforced at 8 threads\n");

    /* Space teardown runs in the desktop's housekeeping pass after the status is
     * collected; give it a bounded moment rather than assuming it is immediate. */
    int listed = 1;
    for (int attempt = 0; attempt < 100 && listed; attempt++) {
        listed = sandbox_listing_has(" restricted ");
        if (listed) {
            struct timespec delay = {.tv_sec = 0, .tv_nsec = 10 * 1000 * 1000};
            nanosleep(&delay, NULL);
        }
    }
    require(!listed, "/sys/sandbox empty after children exit");
    if (broker_shm >= 0) {
        close(broker_shm);
    }
    shm_unlink(BROKER_SHM);
    shm_unlink(CHILD_SHM);
    if (service >= 0) {
        close(service);
    }
    require(failed_checks == 0, "supervisor checks");
    if (failed_checks != 0) {
        return 1;
    }
    printf("ff-sandbox PASS probes=%d quota=killed threads=8\n", probe_checks);
    return 0;
}
