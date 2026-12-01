/* The image exec tests replace a process with.
 *
 * It reports what the new image can observe: its own PID (which must equal the
 * PID of the process that called exec), argc/argv, the environment, and the
 * descriptors that were inherited. Output uses write(2) so every line is
 * delivered before the process exits, without stdio buffering.
 *
 * Modes:
 *   fds    - check descriptors 3 (pipe), 6 (eventfd), 7 (timerfd), 8 (socket)
 *            and that 5 (close-on-exec) is gone.
 *   empty  - expect argc == 0, the empty argument list.
 *   execl  - just report the image and arguments.
 */
// stoat-stack: 96
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/eventfd.h>
#include <sys/timerfd.h>
#include <unistd.h>

static void say(const char *format, ...)
{
    char text[320];
    va_list arguments;
    va_start(arguments, format);
    int length = vsnprintf(text, sizeof text, format, arguments);
    va_end(arguments);
    if (length > 0) {
        if (length > (int)sizeof text - 1) {
            length = (int)sizeof text - 1;
        }
        (void)write(1, text, (size_t)length);
    }
}

/* Whether a descriptor number is open in this image. */
static int open_number(int fd)
{
    errno = 0;
    return fcntl(fd, F_GETFD) >= 0;
}

static int check_descriptors(void)
{
    int ok = 1;

    char payload[16];
    memset(payload, 0, sizeof payload);
    ssize_t n = read(3, payload, 5);
    int pipe_ok = n == 5 && memcmp(payload, "hello", 5) == 0;
    say("execprobe: fd3=[%s] %s\n", pipe_ok ? payload : "", pipe_ok ? "ok" : "bad");
    ok &= pipe_ok;

    eventfd_t counter = 0;
    int event_ok = read(6, &counter, sizeof counter) == (ssize_t)sizeof counter && counter == 1;
    say("execprobe: fd6=eventfd value=%llu %s\n", (unsigned long long)counter, event_ok ? "ok" : "bad");
    ok &= event_ok;

    struct pollfd timer_wait = {.fd = 7, .events = POLLIN, .revents = 0};
    uint64_t expirations = 0;
    int timer_ok = poll(&timer_wait, 1, 1000) == 1 && read(7, &expirations, sizeof expirations) == (ssize_t)sizeof expirations &&
                   expirations >= 1;
    say("execprobe: fd7=timerfd expirations=%llu %s\n", (unsigned long long)expirations, timer_ok ? "ok" : "bad");
    ok &= timer_ok;

    char socket_payload[8];
    memset(socket_payload, 0, sizeof socket_payload);
    ssize_t received = read(8, socket_payload, 4);
    int socket_ok = received == 4 && memcmp(socket_payload, "sock", 4) == 0;
    say("execprobe: fd8=[%s] %s\n", socket_ok ? socket_payload : "", socket_ok ? "ok" : "bad");
    ok &= socket_ok;

    int cloexec_open = open_number(5);
    say("execprobe: cloexec=%s\n", cloexec_open ? "still-open" : "closed");
    ok &= !cloexec_open;

    return ok ? 0 : 9;
}

int main(int argc, char **argv)
{
    say("execprobe: image=execprobe pid=%d argc=%d\n", (int)getpid(), argc);
    for (int i = 0; i < argc && i < 8; i++) {
        say("execprobe: argv[%d]=[%s]\n", i, argv[i]);
    }
    const char *variable = getenv("PROBE_ENV");
    say("execprobe: env=[%s]\n", variable ? variable : "(unset)");
    const char *expected = getenv("EXPECT_PID");
    if (expected) {
        int preserved = atoi(expected) == (int)getpid();
        say("execprobe: pid-preserved=%s\n", preserved ? "yes" : "no");
        if (!preserved) {
            return 10;
        }
    }
    if (argc == 0) {
        int empty = argv[0] == NULL;
        say("execprobe: empty-argv=%s\n", empty ? "ok" : "bad");
        return empty ? 0 : 11;
    }
    const char *mode = argc > 1 ? argv[1] : "fds";
    if (strcmp(mode, "empty") == 0) {
        say("execprobe: empty-argv=bad (argc=%d)\n", argc);
        return 11;
    }
    if (strcmp(mode, "fds") == 0) {
        return check_descriptors();
    }
    return 0;
}
