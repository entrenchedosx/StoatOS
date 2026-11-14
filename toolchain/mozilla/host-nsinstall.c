/* Native Windows host `nsinstall` for the TigerOS SpiderMonkey cross build.
 *
 * Mozilla does not build config/nsinstall.c when HOST_OS_ARCH is WINNT; normal
 * Windows builds get nsinstall.exe from MozillaBuild. This launcher supplies the
 * same tool by running Mozilla's own config/nsinstall.py with the host Python,
 * forwarding every argument and the exit status. It is a host build utility,
 * not part of the TigerOS target runtime.
 */
#include <process.h>
#include <stdio.h>
#include <stdlib.h>

#ifndef NSINSTALL_PY
#  define NSINSTALL_PY "nsinstall.py"
#endif

int main(int argc, char **argv) {
    const char *python = getenv("PYTHON");
    if (!python || !*python) {
        python = "python.exe";
    }

    char **child = (char **)calloc((size_t)argc + 2, sizeof(char *));
    if (!child) {
        return 127;
    }
    child[0] = (char *)python;
    child[1] = NSINSTALL_PY;
    for (int i = 1; i < argc; i++) {
        child[i + 1] = argv[i];
    }

    intptr_t status = _spawnvp(_P_WAIT, python, (const char *const *)child);
    free(child);
    if (status < 0) {
        fprintf(stderr, "nsinstall: cannot run %s\n", python);
        return 127;
    }
    return (int)status;
}
