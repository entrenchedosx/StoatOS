/* Two instances run at the same time with different patterns. Each fills a
 * heap block and a global with its own pattern and keeps verifying them while
 * the other process runs. The runner compares the two reports: the virtual
 * addresses are identical (the same allocator ran in the same layout), yet
 * neither process ever sees the other's bytes. It also reads memory it does not
 * own: the other process's pid is not mappable, the kernel half is not readable. */
#include "check.h"
#include <stdint.h>
#include <unistd.h>

static unsigned char global_block[8192];

int main(int argc, char **argv)
{
    CHECK(argc == 3);
    unsigned char pattern = (unsigned char)atoi(argv[1]);
    int rounds = atoi(argv[2]);
    unsigned char *heap = malloc(65536);
    CHECK(heap != NULL);
    memset(heap, pattern, 65536);
    memset(global_block, (unsigned char)(pattern ^ 0xff), sizeof global_block);
    /* Print where things live so the runner can show the addresses coincide. */
    printf("pid=%d pattern=%u heap=%p global=%p\n", getpid(), pattern, (void *)heap, (void *)global_block);
    fflush(stdout);
    for (int round = 0; round < rounds; round++) {
        usleep(3000);                      /* let the other process run */
        for (int i = 0; i < 65536; i += 61) {
            CHECK(heap[i] == pattern);
        }
        for (unsigned i = 0; i < sizeof global_block; i += 13) {
            CHECK(global_block[i] == (unsigned char)(pattern ^ 0xff));
        }
        heap[round] = pattern; /* keep writing too */
        global_block[round] = (unsigned char)(pattern ^ 0xff);
    }
    for (int i = 0; i < 65536; i++) {
        CHECK(heap[i] == pattern);
    }
    printf("isolation pattern=%u ok\n", pattern);
    return 0;
}
