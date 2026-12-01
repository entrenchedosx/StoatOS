/* Persistence across a power cycle. "write" creates a file in /home with
 * deterministic content larger than the pipe and block sizes involved and
 * flushes it to the disk; "verify" (run after the machine was restarted on the
 * same disk) reads it back and compares every byte. */
// stoat-stack: 96
#include "check.h"
#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>

#define DIR_PATH "/home/stoat/ctest"
#define FILE_PATH DIR_PATH "/persist.dat"
#define SIZE 300000UL
#define HEADER "STOATOS-PERSIST-1\n"

static unsigned char content(unsigned long position)
{
    unsigned long x = position * 2654435761UL + 12345;
    return (unsigned char)(x >> 13);
}

static void write_phase(void)
{
    mkdir(DIR_PATH, 0755);
    int fd = open(FILE_PATH, O_WRONLY | O_CREAT | O_TRUNC);
    CHECK(fd >= 0);
    CHECK(write(fd, HEADER, sizeof HEADER - 1) == (ssize_t)(sizeof HEADER - 1));
    static unsigned char chunk[10000];
    for (unsigned long done = 0; done < SIZE;) {
        size_t n = SIZE - done < sizeof chunk ? SIZE - done : sizeof chunk;
        for (size_t i = 0; i < n; i++) {
            chunk[i] = content(done + i);
        }
        CHECK(write(fd, chunk, n) == (ssize_t)n);
        done += n;
    }
    CHECK(fsync(fd) == 0);
    CHECK(close(fd) == 0);
    struct stat st;
    CHECK(stat(FILE_PATH, &st) == 0 && st.st_size == (off_t)(SIZE + sizeof HEADER - 1));
    printf("persist: wrote %lu bytes\n", (unsigned long)st.st_size);
}

static void verify_phase(void)
{
    int fd = open(FILE_PATH, O_RDONLY);
    CHECK(fd >= 0);
    char header[sizeof HEADER];
    CHECK(read(fd, header, sizeof HEADER - 1) == (ssize_t)(sizeof HEADER - 1));
    header[sizeof HEADER - 1] = 0;
    CHECK(strcmp(header, HEADER) == 0);
    static unsigned char chunk[10000];
    unsigned long total = 0;
    for (;;) {
        ssize_t n = read(fd, chunk, sizeof chunk);
        CHECK(n >= 0);
        if (n == 0) {
            break;
        }
        for (ssize_t i = 0; i < n; i++) {
            CHECK(chunk[i] == content(total + (unsigned long)i));
        }
        total += (unsigned long)n;
    }
    CHECK(total == SIZE);
    CHECK(close(fd) == 0);
    CHECK(unlink(FILE_PATH) == 0);
    printf("persist: verified %lu bytes\n", total);
}

int main(int argc, char **argv)
{
    CHECK(argc == 2);
    if (strcmp(argv[1], "write") == 0) {
        write_phase();
    } else if (strcmp(argv[1], "verify") == 0) {
        verify_phase();
    } else {
        CHECK(0 && "unknown phase");
    }
    PASS("persist");
}
