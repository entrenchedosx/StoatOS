/*
 * Dynamically linked acceptance program: ET_DYN with
 * PT_INTERP=/lib/ld-stoatos.so and DT_NEEDED=libnative.so. The kernel loads it
 * and the interpreter; the interpreter loads the library, relocates both and
 * transfers control here. `--fd` additionally checks that exec kept descriptor
 * 3 and closed the close-on-exec descriptor 4.
 */
// stoat-link: libnative.so
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

extern int native_add(int left, int right);
extern int native_counter_value(void);
extern int native_ctor_ran(void);
extern const char *native_name(void);

int main(int argc, char **argv)
{
    int sum = native_add(20, 22);
    printf("dynmain: lib=%s add=%d ctor=%d counter=%d\n", native_name(), sum, native_ctor_ran(), native_counter_value());
    if (argc > 1 && strcmp(argv[1], "--fd") == 0) {
        errno = 0;
        int kept = fcntl(3, F_GETFD);
        int kept_errno = errno;
        errno = 0;
        int closed = fcntl(4, F_GETFD);
        int closed_errno = errno;
        printf("dynmain: fd3=%d fd3_errno=%d fd4=%d fd4_errno=%d\n", kept, kept_errno, closed, closed_errno);
    }
    return sum == 42 ? 42 : 1;
}
