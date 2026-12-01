// StoatOS dnstest: resolves a fixed list of names through the kernel resolver and prints, for each,
// the address or the errno and how long the lookup took. It is driven by the host-side DNS fixture
// (`cargo xtask dnstest`), which answers each name in a scripted way and counts the queries it saw.
// stoat-stack: 96
#include <arpa/inet.h>
#include <errno.h>
#include <netdb.h>
#include <stdio.h>
#include <string.h>
#include <stoat/stoat.h>
#include <time.h>
#include <unistd.h>

static long now_ms(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (long)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

static void lookup(const char *name)
{
    long started = now_ms();
    struct hostent *host = gethostbyname(name);
    int saved = errno;
    long elapsed = now_ms() - started;
    if (host) {
        char address[INET_ADDRSTRLEN];
        inet_ntop(AF_INET, host->h_addr, address, sizeof address);
        printf("dnstest: name=%s result=%s ms=%ld\n", name, address, elapsed);
    } else {
        printf("dnstest: name=%s errno=%d ms=%ld\n", name, saved, elapsed);
    }
}

int main(void)
{
    char text[512];
    /* The interface is configured statically, but the NIC is only polled once the desktop loop runs. */
    for (int attempt = 0; attempt < 100; attempt++) {
        long length = stoat_syscall(STOAT_SYS_NET_INFO, (long)text, (long)(sizeof text - 1), 0, 0);
        if (length > 0) {
            text[length] = 0;
            if (strstr(text, "state=connected")) {
                break;
            }
        }
        usleep(100000);
    }
    static const char *const names[] = {
        "ok.test",       "nx.test",      "noanswer.test", "servfail.test", "refused.test", "bad.test", "wrongid.test", "wrongname.test",
        "slow.test",     "late.test",    "lose1.test",    "lose2.test",    "dead.test",     "ok.test", /* second lookup: cached, no query */
    };
    for (unsigned i = 0; i < sizeof names / sizeof names[0]; i++) {
        lookup(names[i]);
    }
    printf("dnstest: DONE\n");
    return 0;
}
