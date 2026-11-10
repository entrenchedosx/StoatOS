/* Hostile arguments straight to the kernel: null, kernel-half and unmapped
 * pointers, read-only memory handed out as an output buffer, wrapping and huge
 * lengths, malformed spawn requests. Each call must be refused with the exact
 * error and must neither crash nor hang the kernel. */
#include "check.h"
#include <stdint.h>
#include <tiger/syscall.h>

#define SYS(n, a, b, c, d) tiger_syscall((n), (long)(a), (long)(b), (long)(c), (long)(d))

#define KERNEL_ADDRESS ((long)0xffff800000100000UL)
#define UNMAPPED_ADDRESS ((long)0x400000000000UL)

static const char read_only_text[] = "this string lives in a read-only segment";

static void pointers_to_data_transfers(int pipe_read, int pipe_write)
{
    char buffer[16];
    long bad[] = {0, 8, KERNEL_ADDRESS, UNMAPPED_ADDRESS, (long)read_only_text, -1L, UNMAPPED_ADDRESS + 0x1000};
    for (unsigned i = 0; i < sizeof bad / sizeof bad[0]; i++) {
        /* Writing from an invalid address, or reading into one. The read-only
         * text is a valid source but never a valid destination. */
        int source_valid = bad[i] == (long)read_only_text;
        if (!source_valid) {
            CHECK_RAW(SYS(TIGER_SYS_WRITE, pipe_write, bad[i], 8, 0), -14);
        }
        CHECK_RAW(SYS(TIGER_SYS_READ, 0, bad[i], 8, 0), -14); /* even before anything could block */
        CHECK_RAW(SYS(TIGER_SYS_FSTAT, pipe_read, bad[i], 40, 0), -14);
    }
    CHECK(SYS(TIGER_SYS_WRITE, pipe_write, read_only_text, 4, 0) == 4); /* reading read-only memory is fine */
    CHECK(SYS(TIGER_SYS_READ, pipe_read, buffer, 4, 0) == 4 && memcmp(buffer, "this", 4) == 0);
    /* Lengths that wrap the address space or dwarf it. */
    CHECK_RAW(SYS(TIGER_SYS_WRITE, pipe_write, -4L, 16, 0), -14);
    CHECK_RAW(SYS(TIGER_SYS_WRITE, pipe_write, buffer, 1UL << 62, 0), -14);
    CHECK_RAW(SYS(TIGER_SYS_WRITE, pipe_write, buffer, -1L, 0), -14);
    CHECK_RAW(SYS(TIGER_SYS_READ, pipe_read, buffer, 1UL << 62, 0), -14);
    CHECK_RAW(SYS(TIGER_SYS_READ, pipe_read, -8L, 16, 0), -14);
    /* A zero-length transfer touches nothing, but the descriptor must be valid. */
    CHECK_RAW(SYS(TIGER_SYS_WRITE, 77, 0, 0, 0), -9);
}

static void paths_and_sizes(void)
{
    char path[] = "/etc/motd";
    CHECK_RAW(SYS(TIGER_SYS_OPEN, 0, 5, 0, 0), -14);
    CHECK_RAW(SYS(TIGER_SYS_OPEN, KERNEL_ADDRESS, 5, 0, 0), -14);
    CHECK_RAW(SYS(TIGER_SYS_OPEN, path, 0, 0, 0), -22);
    CHECK_RAW(SYS(TIGER_SYS_OPEN, path, 256, 0, 0), -22);
    CHECK_RAW(SYS(TIGER_SYS_OPEN, path, -1L, 0, 0), -22);
    CHECK_RAW(SYS(TIGER_SYS_OPEN, path, 1UL << 40, 0, 0), -22);
    CHECK_RAW(SYS(TIGER_SYS_OPEN, path, 9, 1UL << 33, 0), -22); /* flags that do not fit 32 bits */
    char invalid_utf8[] = {'/', (char)0xff, (char)0xfe, 0};
    CHECK_RAW(SYS(TIGER_SYS_OPEN, invalid_utf8, 3, 0, 0), -22);
    CHECK_RAW(SYS(TIGER_SYS_CHDIR, 0, 3, 0, 0), -14);
    CHECK_RAW(SYS(TIGER_SYS_STAT_25, 0, 3, path, 40), -14);
    CHECK_RAW(SYS(TIGER_SYS_STAT_25, path, 9, 0, 40), -14);
    CHECK_RAW(SYS(TIGER_SYS_STAT_25, path, 9, path, 39), -22);
}

static void output_buffers(void)
{
    char buffer[8];
    CHECK_RAW(SYS(TIGER_SYS_GETCWD, 0, 100, 0, 0), -14);
    CHECK_RAW(SYS(TIGER_SYS_GETCWD, KERNEL_ADDRESS, 100, 0, 0), -14);
    CHECK_RAW(SYS(TIGER_SYS_GETCWD, buffer, 1, 0, 0), -34); /* ERANGE: "/home/tiger" does not fit */
    CHECK_RAW(SYS(TIGER_SYS_PIPE, 0, 0, 0, 0), -14);
    CHECK_RAW(SYS(TIGER_SYS_PIPE, KERNEL_ADDRESS, 0, 0, 0), -14);
    CHECK_RAW(SYS(TIGER_SYS_PIPE, read_only_text, 0, 0, 0), -14);
    CHECK_RAW(SYS(TIGER_SYS_CLOCK_GETTIME, 0, 0, 0, 0), -14);
    CHECK_RAW(SYS(TIGER_SYS_CLOCK_GETTIME, 1, KERNEL_ADDRESS, 0, 0), -14);
    CHECK_RAW(SYS(TIGER_SYS_CLOCK_GETTIME, 99, buffer, 0, 0), -22);
    CHECK_RAW(SYS(TIGER_SYS_ABI_INFO, 0, 64, 0, 0), -14);
    CHECK_RAW(SYS(TIGER_SYS_ABI_INFO, buffer, 63, 0, 0), -22);
    CHECK_RAW(SYS(TIGER_SYS_ABI_INFO, read_only_text, 64, 0, 0), -14);
}

static void descriptor_arguments(void)
{
    char buffer[8];
    CHECK_RAW(SYS(TIGER_SYS_LSEEK, 0, 0, 0, 0), -29); /* the console cannot seek */
    int fd = (int)SYS(TIGER_SYS_OPEN, "/etc", 4, 0, 0);
    CHECK(fd >= 3);
    CHECK_RAW(SYS(TIGER_SYS_LSEEK, fd, 0, 9, 0), -22);
    CHECK_RAW(SYS(TIGER_SYS_READDIR, fd, buffer, 100, 0), -22);     /* smaller than one record */
    CHECK_RAW(SYS(TIGER_SYS_READDIR, fd, 0, 272, 0), -14);
    CHECK_RAW(SYS(TIGER_SYS_READDIR, fd, KERNEL_ADDRESS, 272, 0), -14);
    CHECK_RAW(SYS(TIGER_SYS_READDIR, 0, buffer, 272, 0), -20);       /* the console is not a directory */
    CHECK_RAW(SYS(TIGER_SYS_LSEEK, fd, 5, 0, 0), -22);              /* a directory position counts whole records */
    CHECK_RAW(SYS(TIGER_SYS_CLOSE, fd, 0, 0, 0), 0);
    CHECK_RAW(SYS(TIGER_SYS_CLOSE, fd, 0, 0, 0), -9);
    CHECK_RAW(SYS(TIGER_SYS_DUP2, 0, 1000, 0, 0), -9);
    CHECK_RAW(SYS(TIGER_SYS_DUP2, 0, (long)1 << 40, 0, 0), -9);
    CHECK_RAW(SYS(TIGER_SYS_CLOSE, (long)1 << 32, 0, 0, 0), -9); /* no truncation to a valid number */
    CHECK_RAW(SYS(TIGER_SYS_CLOSE, (long)(1UL << 32) | 1, 0, 0, 0), -9);
}

static long spawn_with(struct tiger_spawn_spec *spec, long size)
{
    return SYS(TIGER_SYS_SPAWNV, spec, size, 0, 0);
}

static void spawn_requests(void)
{
    char path[] = "/bin/c-exitcode.elf";
    char argv_block[] = "c-exitcode\0" "0";
    struct tiger_spawn_spec good = {
        .path = (uint64_t)path,
        .path_len = sizeof path - 1,
        .argv = (uint64_t)argv_block,
        .argv_len = sizeof argv_block,
        .argc = 2,
        .env = (uint64_t)"",
    };
    struct tiger_spawn_spec spec = good;

    CHECK_RAW(SYS(TIGER_SYS_SPAWNV, 0, sizeof spec, 0, 0), -14);
    CHECK_RAW(SYS(TIGER_SYS_SPAWNV, KERNEL_ADDRESS, sizeof spec, 0, 0), -14);
    CHECK_RAW(spawn_with(&spec, sizeof spec - 1), -22);
    CHECK_RAW(spawn_with(&spec, sizeof spec + 8), -22);
    spec.flags = 1;
    CHECK_RAW(spawn_with(&spec, sizeof spec), -22);

    spec = good;
    spec.argc = 0;
    CHECK_RAW(spawn_with(&spec, sizeof spec), -22);
    spec = good;
    spec.argc = 3; /* the block holds two strings */
    CHECK_RAW(spawn_with(&spec, sizeof spec), -22);
    spec = good;
    spec.argc = 1;
    CHECK_RAW(spawn_with(&spec, sizeof spec), -22);
    spec = good;
    spec.argc = 1000;
    CHECK_RAW(spawn_with(&spec, sizeof spec), -7);
    spec = good;
    spec.argv_len = 1UL << 40;
    CHECK_RAW(spawn_with(&spec, sizeof spec), -7);
    spec = good;
    spec.argv = 0;
    CHECK_RAW(spawn_with(&spec, sizeof spec), -14);
    spec = good;
    spec.argv = KERNEL_ADDRESS;
    CHECK_RAW(spawn_with(&spec, sizeof spec), -14);
    spec = good;
    spec.path = 0;
    CHECK_RAW(spawn_with(&spec, sizeof spec), -14);
    spec = good;
    spec.path_len = 0;
    CHECK_RAW(spawn_with(&spec, sizeof spec), -22);
    spec = good;
    spec.envc = 5; /* count without strings */
    CHECK_RAW(spawn_with(&spec, sizeof spec), -22);

    struct tiger_fd_map map[17] = {0};
    spec = good;
    spec.map = (uint64_t)map;
    spec.map_count = 17;
    CHECK_RAW(spawn_with(&spec, sizeof spec), -22);
    map[0].child = 1;
    map[0].parent = 99; /* not an open descriptor */
    spec.map_count = 1;
    CHECK_RAW(spawn_with(&spec, sizeof spec), -9);
    map[0].child = 128;
    map[0].parent = 1;
    CHECK_RAW(spawn_with(&spec, sizeof spec), -9);
    map[0].child = 5;
    map[1].child = 5;
    map[0].parent = map[1].parent = 1;
    spec.map_count = 2; /* the same child number twice */
    CHECK_RAW(spawn_with(&spec, sizeof spec), -22);
    spec.map = KERNEL_ADDRESS;
    CHECK_RAW(spawn_with(&spec, sizeof spec), -14);

    spec = good;
    char directory[] = "/bin";
    spec.path = (uint64_t)directory;
    spec.path_len = 4;
    CHECK_RAW(spawn_with(&spec, sizeof spec), -21);
    char missing[] = "/bin/does-not-exist.elf";
    spec.path = (uint64_t)missing;
    spec.path_len = sizeof missing - 1;
    CHECK_RAW(spawn_with(&spec, sizeof spec), -2);
    char text[] = "/etc/motd"; /* readable, but not an executable */
    spec.path = (uint64_t)text;
    spec.path_len = sizeof text - 1;
    CHECK_RAW(spawn_with(&spec, sizeof spec), -8);
    spec = good;
    char cwd[] = "/etc/motd";
    spec.cwd = (uint64_t)cwd;
    spec.cwd_len = sizeof cwd - 1;
    CHECK_RAW(spawn_with(&spec, sizeof spec), -20);
}

static void unknown_and_misc(void)
{
    CHECK_RAW(SYS(200, 0, 0, 0, 0), -38); /* an unassigned number */
    /* NOTIFY (89) checks every length, byte and pointer before it shows anything. */
    CHECK_RAW(SYS(TIGER_SYS_NOTIFY, 0, 0, 0, 0), -22);                              /* empty title */
    CHECK_RAW(SYS(TIGER_SYS_NOTIFY, (long)"x", 65, (long)"m", 1), -22);             /* title too long */
    CHECK_RAW(SYS(TIGER_SYS_NOTIFY, (long)"x", 1, (long)"m", 181), -22);            /* message too long */
    CHECK_RAW(SYS(TIGER_SYS_NOTIFY, (long)"a\nb", 3, (long)"m", 1), -22);           /* control byte in the title */
    CHECK_RAW(SYS(TIGER_SYS_NOTIFY, (long)"\xff\xfe", 2, (long)"m", 1), -22);      /* not UTF-8 */
    CHECK_RAW(SYS(TIGER_SYS_NOTIFY, KERNEL_ADDRESS, 4, (long)"m", 1), -14);         /* kernel pointer */
    CHECK_RAW(SYS(TIGER_SYS_NOTIFY, (long)"x", 1, KERNEL_ADDRESS, 4), -14);         /* kernel pointer */
    CHECK_RAW(SYS(TIGER_SYS_NOTIFY, (long)"ctest", 5, (long)"badptr checks", 13), 0); /* a valid notice */
    CHECK_RAW(SYS(1000, 0, 0, 0, 0), -38);
    CHECK_RAW(SYS(-1L, 0, 0, 0, 0), -38);
    CHECK_RAW(SYS(TIGER_SYS_WAIT_13, 999999, 0, 0, 0), -2); /* not our child */
    CHECK_RAW(SYS(TIGER_SYS_WAIT_13, 0, 0, 0, 0), -2);
    CHECK_RAW(SYS(TIGER_SYS_FREE_15, 0x1000, 1, 0, 0), -22);
}

int main(void)
{
    int p[2];
    CHECK(SYS(TIGER_SYS_PIPE, p, 0, 0, 0) == 0);
    pointers_to_data_transfers(p[0], p[1]);
    paths_and_sizes();
    output_buffers();
    descriptor_arguments();
    spawn_requests();
    unknown_and_misc();
    PASS("badptr");
}
