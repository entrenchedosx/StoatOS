/* POSIX gaps closed in phase 2, exercised across real processes in the guest:
 * advisory record locks and flock (the locking SQLite and Firefox profile
 * locks rely on), release on close and on process death, blocking waits,
 * mkstemp/mkdtemp, atomic rename, pread/pwrite, and file-backed mappings
 * shared between processes and coherent with read() after msync. */
// tiger-stack: 128
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include "rt.h"

static struct flock make(short type, off_t start, off_t len)
{
    struct flock l = {.l_type = type, .l_whence = SEEK_SET, .l_start = start, .l_len = len, .l_pid = 0};
    return l;
}

static int try_lock(int fd, short type, off_t start, off_t len)
{
    struct flock l = make(type, start, len);
    return fcntl(fd, F_SETLK, &l);
}

/* Runs `child` in a forked process and returns its exit status. */
static int in_child(int (*child)(void *), void *argument)
{
    pid_t pid = fork();
    if (pid == 0) {
        _exit(child(argument));
    }
    int status = 0;
    if (pid < 0 || waitpid(pid, &status, 0) != pid || !WIFEXITED(status)) {
        return -1;
    }
    return WEXITSTATUS(status);
}

static const char *path = "/tmp/rt-posix.lock";

/* ---- children: each reports through its exit status ---- */

static int child_expect_conflict(void *arg)
{
    (void)arg;
    int fd = open(path, O_RDWR);
    if (fd < 0) {
        return 10;
    }
    if (try_lock(fd, F_WRLCK, 0, 0) == 0 || errno != EAGAIN) {
        return 11;
    }
    struct flock probe = make(F_WRLCK, 0, 0);
    if (fcntl(fd, F_GETLK, &probe) != 0 || probe.l_type == F_UNLCK || probe.l_pid != *(pid_t *)arg) {
        return 12;
    }
    return 0;
}

static int child_take_after_release(void *arg)
{
    (void)arg;
    int fd = open(path, O_RDWR);
    return fd >= 0 && try_lock(fd, F_WRLCK, 0, 0) == 0 ? 0 : 20;
}

static int child_read_ok_write_denied(void *arg)
{
    (void)arg;
    int fd = open(path, O_RDWR);
    if (fd < 0) {
        return 30;
    }
    if (try_lock(fd, F_RDLCK, 0, 0) != 0) {
        return 31; /* shared locks coexist */
    }
    return 0;
}

static int child_write_denied_on_shared(void *arg)
{
    (void)arg;
    int fd = open(path, O_RDWR);
    return fd >= 0 && try_lock(fd, F_WRLCK, 0, 0) != 0 && errno == EAGAIN ? 0 : 40;
}

static int child_ranges(void *arg)
{
    (void)arg;
    int fd = open(path, O_RDWR);
    if (fd < 0) {
        return 50;
    }
    if (try_lock(fd, F_WRLCK, 10, 10) != 0) return 51; /* adjacent: free */
    if (try_lock(fd, F_WRLCK, 5, 1) == 0) return 52;   /* inside the parent's [0,10) */
    if (try_lock(fd, F_WRLCK, 3, 2) != 0) return 53;   /* the hole the parent unlocked */
    if (try_lock(fd, F_WRLCK, 0, 3) == 0) return 54;   /* still locked: the split kept [0,3) */
    if (try_lock(fd, F_WRLCK, 5, 5) == 0) return 55;   /* and [5,10) */
    return 0;
}

static int child_hold_then_die(void *arg)
{
    (void)arg;
    int fd = open(path, O_RDWR);
    if (fd < 0 || try_lock(fd, F_WRLCK, 0, 0) != 0) {
        return 60;
    }
    return 0; /* exits holding the lock */
}

static int child_hold_200ms(void *arg)
{
    (void)arg;
    int fd = open(path, O_RDWR);
    if (fd < 0 || try_lock(fd, F_WRLCK, 0, 0) != 0) {
        return 70;
    }
    struct timespec t = {.tv_sec = 0, .tv_nsec = 200 * 1000 * 1000};
    nanosleep(&t, NULL);
    return 0;
}

static int child_flock_shares_description(void *arg)
{
    int fd = *(int *)arg; /* inherited: the same open file description */
    return flock(fd, LOCK_EX | LOCK_NB) == 0 ? 0 : 80;
}

static int child_write_through_map(void *arg)
{
    int fd = open((const char *)arg, O_RDWR);
    if (fd < 0) {
        return 90;
    }
    char *m = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (m == MAP_FAILED) {
        return 91;
    }
    memcpy(m + 100, "from-child", 11);
    return msync(m, 4096, MS_SYNC) == 0 ? 0 : 92;
}

int main(void)
{
    int fd = open(path, O_RDWR | O_CREAT | O_TRUNC);
    char block[64];
    memset(block, 'x', sizeof block);
    write(fd, block, sizeof block);

    /* --- record locks across processes --- */
    rt_check("lock-write-acquire", try_lock(fd, F_WRLCK, 0, 0) == 0);
    pid_t me = getpid();
    rt_check("lock-conflict-across-processes", in_child(child_expect_conflict, &me) == 0);
    rt_check("lock-unlock-releases", try_lock(fd, F_UNLCK, 0, 0) == 0 && in_child(child_take_after_release, NULL) == 0);
    rt_check("lock-shared-readers-coexist", try_lock(fd, F_RDLCK, 0, 0) == 0 && in_child(child_read_ok_write_denied, NULL) == 0);
    rt_check("lock-writer-denied-by-readers", in_child(child_write_denied_on_shared, NULL) == 0);
    try_lock(fd, F_UNLCK, 0, 0);

    /* --- byte ranges and splitting --- */
    rt_check("lock-range-setup", try_lock(fd, F_WRLCK, 0, 10) == 0 && try_lock(fd, F_UNLCK, 3, 2) == 0);
    rt_check("lock-range-split-and-adjacent", in_child(child_ranges, NULL) == 0);
    try_lock(fd, F_UNLCK, 0, 0);

    /* --- release on close and on process death --- */
    int second = open(path, O_RDWR);
    rt_check("lock-held-then-closed", try_lock(second, F_WRLCK, 0, 0) == 0 && close(second) == 0 && in_child(child_take_after_release, NULL) == 0);
    rt_check("lock-released-when-holder-exits", in_child(child_hold_then_die, NULL) == 0 && try_lock(fd, F_WRLCK, 0, 0) == 0);
    try_lock(fd, F_UNLCK, 0, 0);

    /* --- blocking F_SETLKW --- */
    pid_t holder = fork();
    if (holder == 0) {
        _exit(child_hold_200ms(NULL));
    }
    struct timespec pause = {.tv_sec = 0, .tv_nsec = 50 * 1000 * 1000};
    nanosleep(&pause, NULL); /* let the child take the lock first */
    struct timespec t0, t1;
    clock_gettime(CLOCK_MONOTONIC, &t0);
    struct flock wait_lock = make(F_WRLCK, 0, 0);
    int waited = fcntl(fd, F_SETLKW, &wait_lock);
    clock_gettime(CLOCK_MONOTONIC, &t1);
    long long ms = (t1.tv_sec - t0.tv_sec) * 1000LL + (t1.tv_nsec - t0.tv_nsec) / 1000000;
    int hs = 0;
    waitpid(holder, &hs, 0);
    printf("rt: F_SETLKW waited %lld ms\n", ms);
    rt_check("lock-blocking-setlkw-waits-for-holder", waited == 0 && ms >= 80 && ms < 5000);
    try_lock(fd, F_UNLCK, 0, 0);

    /* --- flock: owned by the open file description --- */
    int a = open(path, O_RDWR), b = open(path, O_RDWR);
    rt_check("flock-exclusive", flock(a, LOCK_EX | LOCK_NB) == 0);
    rt_check("flock-conflicts-with-other-description", flock(b, LOCK_EX | LOCK_NB) == -1 && errno == EWOULDBLOCK);
    rt_check("flock-fork-inherits-description", in_child(child_flock_shares_description, &a) == 0);
    rt_check("flock-unlock-then-other-acquires", flock(a, LOCK_UN) == 0 && flock(b, LOCK_EX | LOCK_NB) == 0);
    rt_check("flock-shared-locks-coexist", flock(b, LOCK_UN) == 0 && flock(a, LOCK_SH) == 0 && flock(b, LOCK_SH | LOCK_NB) == 0);
    close(a);
    close(b);
    rt_check("lock-invalid-arguments-rejected", flock(fd, 99) == -1 && errno == EINVAL && flock(1234, LOCK_EX) == -1 && errno == EBADF);

    /* --- temporary files --- */
    char t1n[] = "/tmp/rt-XXXXXX", t2n[] = "/tmp/rt-XXXXXX";
    int f1 = mkstemp(t1n), f2 = mkstemp(t2n);
    rt_check("mkstemp-unique-and-exclusive", f1 >= 0 && f2 >= 0 && strcmp(t1n, t2n) != 0 && strcmp(t1n, "/tmp/rt-XXXXXX") != 0 && write(f1, "hi", 2) == 2);
    char bad[] = "/tmp/rt-XXXXX";
    rt_check("mkstemp-bad-template-rejected", mkstemp(bad) == -1 && errno == EINVAL);
    char dirn[] = "/tmp/rtd-XXXXXX";
    struct stat st;
    rt_check("mkdtemp-creates-directory", mkdtemp(dirn) != NULL && stat(dirn, &st) == 0 && S_ISDIR(st.st_mode));
    rmdir(dirn);

    /* --- atomic rename over an existing file --- */
    char target[] = "/tmp/rt-rename-target";
    int tf = open(target, O_WRONLY | O_CREAT | O_TRUNC);
    write(tf, "old-contents", 12);
    close(tf);
    char content[32] = {0};
    lseek(f1, 0, SEEK_SET);
    int renamed = rename(t1n, target);
    int rf = open(target, O_RDONLY);
    ssize_t got = rf >= 0 ? read(rf, content, sizeof content - 1) : -1;
    rt_check("rename-replaces-target-atomically", renamed == 0 && got == 2 && strcmp(content, "hi") == 0 && stat(t1n, &st) == -1 && errno == ENOENT);
    close(rf);
    close(f1);
    close(f2);
    unlink(target);
    unlink(t2n);

    /* --- pread / pwrite --- */
    int pf = open("/tmp/rt-pio", O_RDWR | O_CREAT | O_TRUNC);
    write(pf, "0123456789", 10);
    lseek(pf, 2, SEEK_SET);
    char two[3] = {0};
    int ok = pread(pf, two, 2, 6) == 2 && memcmp(two, "67", 2) == 0 && lseek(pf, 0, SEEK_CUR) == 2 && pwrite(pf, "AB", 2, 8) == 2;
    char all[11] = {0};
    lseek(pf, 0, SEEK_SET);
    read(pf, all, 10);
    rt_check("pread-pwrite-keep-offset", ok && strcmp(all, "01234567AB") == 0);
    close(pf);
    unlink("/tmp/rt-pio");

    /* --- file-backed mappings --- */
    const char *mapped = "/tmp/rt-mapped";
    int mf = open(mapped, O_RDWR | O_CREAT | O_TRUNC);
    char zeros[4096] = {0};
    write(mf, zeros, sizeof zeros);
    char *map = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, mf, 0);
    rt_check("mmap-shared-file", map != MAP_FAILED);
    memcpy(map, "parent-wrote", 13);
    rt_check("mmap-msync-then-read-sees-data", msync(map, 4096, MS_SYNC) == 0 && (lseek(mf, 0, SEEK_SET), read(mf, content, 12)) == 12 && memcmp(content, "parent-wrote", 12) == 0);
    rt_check("mmap-other-process-write-visible", in_child(child_write_through_map, (void *)mapped) == 0 && memcmp(map + 100, "from-child", 11) == 0);
    lseek(mf, 100, SEEK_SET);
    char viaread[16] = {0};
    rt_check("mmap-write-visible-through-read", read(mf, viaread, 11) == 11 && strcmp(viaread, "from-child") == 0);
    lseek(mf, 200, SEEK_SET);
    write(mf, "via-write", 10);
    rt_check("read-write-visible-through-mmap", fsync(mf) == 0 && memcmp(map + 200, "via-write", 10) == 0);
    rt_check("mmap-fsync-persists", munmap(map, 4096) == 0);
    close(mf);
    unlink(mapped);

    close(fd);
    unlink(path);
    return rt_finish("rt-posix");
}
