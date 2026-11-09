/*
 * Two kernel threads of one process use the same descriptor at the same time.
 * The C library has no thread layer, so the threads are created with the raw
 * THREAD_CREATE call and use only read, write and the thread-local errno.
 *
 * Shared position: both threads read blocks from one descriptor; together they
 * must see every block exactly once.
 * Append: both threads append records through one O_APPEND descriptor; every
 * record must arrive whole and exactly once.
 */
// tiger-stack: 128
#include "check.h"
#include <fcntl.h>
#include <stdint.h>
#include <sys/stat.h>
#include <tiger/syscall.h>
#include <unistd.h>

#define BLOCK 512
#define BLOCKS 400
#define RECORD 64
#define RECORDS_PER_THREAD 150
#define DIR_PATH "/home/tiger/ctest"

static int shared_fd;
static unsigned char seen[BLOCKS];
static long blocks_read[2];
static volatile int finished[2];

static void thread_done(int id)
{
    finished[id] = 1;
    tiger_syscall(TIGER_SYS_THREAD_EXIT_47, 0, 0, 0, 0);
    for (;;) {
    }
}

static void reader(long id)
{
    unsigned char buffer[BLOCK];
    for (;;) {
        ssize_t n = read(shared_fd, buffer, BLOCK);
        if (n != BLOCK) {
            break;
        }
        unsigned index = buffer[0] | ((unsigned)buffer[1] << 8);
        if (index < BLOCKS) {
            __atomic_fetch_add(&seen[index], 1, __ATOMIC_SEQ_CST);
        }
        blocks_read[id]++;
        if (blocks_read[id] % 7 == 0) {
            usleep(500); /* give the other thread a turn mid-stream */
        }
    }
    thread_done((int)id);
}

static void appender(long id)
{
    char record[RECORD];
    for (int i = 0; i < RECORDS_PER_THREAD; i++) {
        memset(record, (int)('A' + id), sizeof record);
        record[0] = (char)('0' + id);
        record[1] = (char)('0' + i / 100);
        record[2] = (char)('0' + i / 10 % 10);
        record[3] = (char)('0' + i % 10);
        record[RECORD - 1] = '\n';
        if (write(shared_fd, record, sizeof record) != RECORD) {
            break;
        }
        if (i % 5 == 0) {
            usleep(300);
        }
    }
    thread_done((int)id);
}

static void run_two(void (*entry)(long))
{
    finished[0] = finished[1] = 0;
    long a = tiger_syscall(TIGER_SYS_THREAD_CREATE_46, (long)entry, 0, 0, 0);
    long b = tiger_syscall(TIGER_SYS_THREAD_CREATE_46, (long)entry, 1, 0, 0);
    CHECK(a > 0 && b > 0);
    CHECK(tiger_syscall(TIGER_SYS_THREAD_JOIN_48, a, 0, 0, 0) == 0);
    CHECK(tiger_syscall(TIGER_SYS_THREAD_JOIN_48, b, 0, 0, 0) == 0);
    CHECK(finished[0] && finished[1]);
}

static void shared_position(void)
{
    mkdir(DIR_PATH, 0755);
    int fd = open(DIR_PATH "/threads-read.bin", O_WRONLY | O_CREAT | O_TRUNC);
    CHECK(fd >= 0);
    for (int block = 0; block < BLOCKS; block++) {
        unsigned char data[BLOCK];
        memset(data, block * 3, sizeof data);
        data[0] = (unsigned char)(block & 0xff);
        data[1] = (unsigned char)(block >> 8);
        CHECK(write(fd, data, sizeof data) == BLOCK);
    }
    CHECK(close(fd) == 0);

    shared_fd = open(DIR_PATH "/threads-read.bin", O_RDONLY);
    CHECK(shared_fd >= 0);
    run_two(reader);
    CHECK(close(shared_fd) == 0);
    for (int block = 0; block < BLOCKS; block++) {
        if (seen[block] != 1) {
            fprintf(stderr, "block %d was read %d times\n", block, seen[block]);
            exit(1);
        }
    }
    CHECK(blocks_read[0] + blocks_read[1] == BLOCKS);
    CHECK(blocks_read[0] > 0 && blocks_read[1] > 0); /* both really took part */
    printf("threads: %ld + %ld blocks read through one descriptor, each exactly once\n", blocks_read[0], blocks_read[1]);
    CHECK(unlink(DIR_PATH "/threads-read.bin") == 0);
}

static void shared_append(void)
{
    shared_fd = open(DIR_PATH "/threads-append.log", O_WRONLY | O_CREAT | O_TRUNC | O_APPEND);
    CHECK(shared_fd >= 0);
    run_two(appender);
    CHECK(close(shared_fd) == 0);

    struct stat st;
    CHECK(stat(DIR_PATH "/threads-append.log", &st) == 0 && st.st_size == 2 * RECORDS_PER_THREAD * RECORD);
    int fd = open(DIR_PATH "/threads-append.log", O_RDONLY);
    CHECK(fd >= 0);
    static unsigned char count[2][RECORDS_PER_THREAD];
    for (int i = 0; i < 2 * RECORDS_PER_THREAD; i++) {
        char record[RECORD];
        CHECK(read(fd, record, sizeof record) == RECORD);
        int id = record[0] - '0';
        int index = (record[1] - '0') * 100 + (record[2] - '0') * 10 + (record[3] - '0');
        CHECK((id == 0 || id == 1) && index >= 0 && index < RECORDS_PER_THREAD);
        for (int j = 4; j < RECORD - 1; j++) {
            CHECK(record[j] == 'A' + id); /* the record is whole, not mixed with the other thread's */
        }
        CHECK(record[RECORD - 1] == '\n');
        count[id][index]++;
    }
    CHECK(close(fd) == 0);
    for (int id = 0; id < 2; id++) {
        for (int i = 0; i < RECORDS_PER_THREAD; i++) {
            CHECK(count[id][i] == 1);
        }
    }
    printf("threads: %d appended records from two threads, all whole and unique\n", 2 * RECORDS_PER_THREAD);
    CHECK(unlink(DIR_PATH "/threads-append.log") == 0);
}

int main(void)
{
    shared_position();
    blocks_read[0] = blocks_read[1] = 0;
    shared_append();
    PASS("threads");
}
