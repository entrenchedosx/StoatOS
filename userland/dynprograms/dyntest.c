/* Guest test of the in-process dynamic linker (docs/DYNAMIC_LINKING.md).
 *
 * Linked against libdemo.so and libdemo2.so (DT_NEEDED, bound before main),
 * and loading libplug.so with dlopen. Each check prints `rt: PASS <name>` or
 * `rt: FAIL <name>`; the host harness requires the PASS lines. */
// stoat-link: libdemo.so libdemo2.so
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include "rt.h"

extern int demo_add(int, int);
extern int demo_counter;
extern int demo_ctor_state(void);
extern size_t demo_strlen_via_libc(const char *);
extern int demo_tls_bump(int);
extern void demo_set_callback(int (*)(int));
extern int demo_call_back(int);
extern int demo2_sum3(int, int, int);
extern int demo2_counter_via_lib(void);

int plug_dtor_count; /* incremented by libplug.so's destructor */

static int doubler(int v)
{
    return v * 2;
}

static void *tls_thread(void *arg)
{
    int *out = arg;
    out[0] = demo_tls_bump(1); /* a fresh thread sees the template value 7, then 8 */
    out[1] = demo_tls_bump(1);
    return NULL;
}

static int rejected(const char *name)
{
    void *handle = dlopen(name, RTLD_NOW);
    char *message = dlerror();
    if (handle) {
        dlclose(handle);
        return 0;
    }
    printf("rt: dlopen(%s) refused: %s\n", name, message ? message : "(no message)");
    return message != NULL;
}

/* The kernel refuses W+X mappings; ask it directly. */
static int wx_refused(void)
{
    void *page = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (page == MAP_FAILED) {
        return 0;
    }
    int refused = mprotect(page, 4096, PROT_READ | PROT_WRITE | PROT_EXEC) != 0;
    munmap(page, 4096);
    return refused;
}

static int reopen_works(void)
{
    void *h = dlopen("libplug.so", RTLD_NOW);
    int ok = h != NULL;
    if (h) {
        dlclose(h);
    }
    return ok;
}

int main(void)
{
    /* --- link-time dynamic linking: DT_NEEDED libraries bound before main --- */
    rt_check("dyn-needed-function", demo_add(40, 2) == 42);
    rt_check("dyn-needed-chain", demo2_sum3(1, 2, 3) == 6); /* libdemo2 -> libdemo */
    rt_check("dyn-constructor", demo_ctor_state() == 41);
    rt_check("dyn-copy-relocation", demo_counter == 101 && demo2_counter_via_lib() == 101);
    demo_counter = 500;
    rt_check("dyn-data-shared", demo2_counter_via_lib() == 500);
    rt_check("dyn-libc-from-executable", demo_strlen_via_libc("stoatos") == 7);
    demo_set_callback(doubler);
    rt_check("dyn-callback-into-executable", demo_call_back(21) == 42);

    /* --- shared-library TLS --- */
    int main_first = demo_tls_bump(5);
    int main_second = demo_tls_bump(5);
    rt_check("dyn-tls-main-thread", main_first == 12 && main_second == 17);
    pthread_t thread;
    int seen[2] = {0, 0};
    pthread_create(&thread, NULL, tls_thread, seen);
    pthread_join(thread, NULL);
    rt_check("dyn-tls-per-thread", seen[0] == 8 && seen[1] == 9 && demo_tls_bump(0) == 17);

    /* --- run-time loading --- */
    void *self = dlopen(NULL, RTLD_NOW);
    int (*via_main)(int, int) = self ? (int (*)(int, int))dlsym(self, "demo_add") : NULL;
    rt_check("dlopen-null-is-main", via_main != NULL && via_main(1, 2) == 3); /* the address may differ from the executable's PLT stub */
    void *plug = dlopen("libplug.so", RTLD_NOW);
    rt_check("dlopen-search-path", plug != NULL);
    if (plug) {
        int (*mul)(int, int) = (int (*)(int, int))dlsym(plug, "plug_multiply");
        int (*loaded)(void) = (int (*)(void))dlsym(plug, "plug_loaded");
        int (*tls_next)(void) = (int (*)(void))dlsym(plug, "plug_tls_next");
        rt_check("dlsym-function", mul && mul(6, 7) == 42);
        rt_check("dlopen-constructor", loaded && loaded() == 1);
        rt_check("dlopen-tls", tls_next && tls_next() == 1001 && tls_next() == 1002);
        void *(*allocate)(size_t) = (void *(*)(size_t))dlsym(plug, "plug_alloc");
        void *block = allocate ? allocate(64) : NULL;
        rt_check("dlopen-libc-call", block != NULL);
        free(block);
        rt_check("dlsym-missing-symbol", dlsym(plug, "no_such_symbol") == NULL && dlerror() != NULL);
        void *again = dlopen("/lib/libplug.so", RTLD_NOW);
        rt_check("dlopen-refcount-shares", again == plug);
        rt_check("dlclose-first", dlclose(again) == 0 && plug_dtor_count == 0); /* still open once */
        rt_check("dlclose-last-runs-destructor", dlclose(plug) == 0 && plug_dtor_count == 1);
        rt_check("dlclose-stale-handle-rejected", dlclose(plug) != 0 && dlerror() != NULL);
        void *reopened = dlopen("libplug.so", RTLD_NOW);
        int (*mul2)(int, int) = reopened ? (int (*)(int, int))dlsym(reopened, "plug_multiply") : NULL;
        rt_check("dlopen-after-unload", mul2 && mul2(3, 4) == 12);
        if (reopened) {
            dlclose(reopened);
        }
    }
    void *dependent = dlopen("libdemo2.so", RTLD_NOW);
    rt_check("dlopen-already-loaded-needed", dependent != NULL && dlsym(dependent, "demo2_sum3") != NULL);
    if (dependent) {
        dlclose(dependent);
    }
    int (*via_default)(int, int) = (int (*)(int, int))dlsym(RTLD_DEFAULT, "demo_add");
    rt_check("dlsym-default-scope", via_default != NULL && via_default(2, 3) == 5);
    rt_check("needed-library-survives-close", demo_add(1, 1) == 2);

    /* --- rejection of hostile or broken libraries --- */
    rt_check("reject-missing-file", rejected("libnonexistent.so"));
    rt_check("reject-writable-directory", rejected("/tmp/libplug.so"));
    rt_check("reject-relative-path", rejected("../lib/libplug.so"));
    rt_check("reject-path-traversal", rejected("/lib/../tmp/libplug.so"));
    rt_check("reject-undefined-symbol", rejected("libundef.so"));
    rt_check("reject-truncated", rejected("libbad-truncated.so"));
    rt_check("reject-bad-magic", rejected("libbad-magic.so"));
    rt_check("reject-not-et-dyn", rejected("libbad-exec.so"));
    rt_check("reject-wx-segment", rejected("libbad-wx.so"));
    rt_check("reject-reloc-out-of-bounds", rejected("libbad-reloc.so"));
    rt_check("reject-bad-symbol-index", rejected("libbad-symindex.so"));
    rt_check("reject-unsupported-reloc", rejected("libbad-badreloc.so"));
    rt_check("wx-still-refused", wx_refused());
    rt_check("dlopen-works-after-failures", reopen_works());

    return rt_finish("dyntest");
}
