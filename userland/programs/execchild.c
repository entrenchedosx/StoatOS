/* The image an execve() replaces another process with.
 *
 * It is a different program from the caller, so its output proves the image was
 * really replaced. It reports the arguments and environment it was given, the
 * descriptor that must have survived the exec, and the descriptor that was
 * close-on-exec and must be gone. It exits with a fixed status so the parent
 * can prove the PID and the wait status belong to the same process.
 *
 * Output uses write(2) rather than stdio: after an exec the C library state is
 * this image's own, and writing directly means every line is a separate system
 * call whose result can be reported, instead of sitting in a buffer.
 */
// stoat-stack: 96
#include <errno.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include "check.h"

static void say(const char *format, ...)
{
    char text[256];
    va_list arguments;
    va_start(arguments, format);
    int length = vsnprintf(text, sizeof text, format, arguments);
    va_end(arguments);
    if (length <= 0) {
        return;
    }
    if (length > (int)sizeof text - 1) {
        length = (int)sizeof text - 1;
    }
    ssize_t written = write(1, text, (size_t)length);
    if (written != length) {
        char problem[96];
        int saved = errno;
        int size = snprintf(problem, sizeof problem, "execchild: write failed written=%d errno=%d\n", (int)written, saved);
        write(2, problem, (size_t)size);
    }
}

int main(int argc, char **argv)
{
    say("execchild: image=execchild pid=%d argc=%d\n", (int)getpid(), argc);
    for (int i = 0; i < argc; i++) {
        say("execchild: argv[%d]=[%s]\n", i, argv[i]);
    }
    const char *variable = getenv("EXEC_VAR");
    say("execchild: env=[%s]\n", variable ? variable : "(unset)");

    /* Descriptor 3 was duplicated into place before the exec and must survive. */
    char payload[32];
    memset(payload, 0, sizeof payload);
    errno = 0;
    ssize_t n = read(3, payload, sizeof payload - 1);
    say("execchild: inherited=[%s] n=%d errno=%d\n", n > 0 ? payload : "", (int)n, errno);
    close(3);

    /* Descriptor 5 was marked close-on-exec and must not exist any more. */
    errno = 0;
    int flags = fcntl(5, F_GETFD);
    say("execchild: cloexec=%s\n", flags < 0 && errno == EBADF ? "closed" : "still-open");

    /* The new image's own state starts from scratch: a fresh process would also
     * print this, which is the point. */
    static int counter = 0;
    counter++;
    say("execchild: counter=%d\n", counter);
    return 7;
}
