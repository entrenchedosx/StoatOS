/*
 * StoatWin per-thread TLS acceptance fixture.
 *
 * A custom-entry PE32+ image with a TLS directory, two __thread variables and
 * a callback. It creates two real Windows threads. Each thread must receive
 * its own TEB/TLS block, its own copy of the non-zero template, and a
 * DLL_THREAD_ATTACH callback before its start routine. The main thread keeps
 * its own value while the workers write distinct values through the
 * GS:[0x58] TLS index path, then the workers are joined and the main value is
 * checked again. DLL_THREAD_DETACH must fire for both workers.
 *
 * The TLS directory and template are written explicitly because the fixture
 * is linked with -nostdlib and has no CRT-provided _tls_used symbol.
 */
#include "common.h"

unsigned long _tls_index = 0;
extern __thread int tls_value;
extern __thread int tls_callback_seen;
extern char _tls_start, _tls_end;

static volatile int process_attaches;
static volatile int process_detaches;
static volatile int thread_attaches;
static volatile int thread_detaches;
static volatile int thread_starts;
static volatile int thread_passes;
static volatile int release_threads;
static volatile int seen[2];
static unsigned long long main_teb_self;
static unsigned long long main_tls_array;
static unsigned long long teb_selves[2];
static unsigned long long tls_arrays[2];

static unsigned long long read_teb_self(void)
{
    unsigned long long value;
    __asm__ volatile("movq %%gs:0x30, %0" : "=r"(value));
    return value;
}

static unsigned long long read_tls_array(void)
{
    unsigned long long value;
    __asm__ volatile("movq %%gs:0x58, %0" : "=r"(value));
    return value;
}

static void NTAPI tls_callback(PVOID module, DWORD reason, PVOID reserved)
{
    (void)module;
    (void)reserved;
    if (reason == DLL_PROCESS_ATTACH) {
        __atomic_add_fetch(&process_attaches, 1, __ATOMIC_SEQ_CST);
        tls_callback_seen = 1; /* this is the main thread's TLS block */
    } else if (reason == DLL_THREAD_ATTACH) {
        __atomic_add_fetch(&thread_attaches, 1, __ATOMIC_SEQ_CST);
        tls_callback_seen = 2; /* this is the new thread's TLS block */
    } else if (reason == DLL_THREAD_DETACH) {
        __atomic_add_fetch(&thread_detaches, 1, __ATOMIC_SEQ_CST);
        tls_callback_seen = 3;
    } else if (reason == DLL_PROCESS_DETACH) {
        __atomic_add_fetch(&process_detaches, 1, __ATOMIC_SEQ_CST);
        /* Append to the report line the main thread wrote just before
         * ExitProcess: the terminal records the completed line, so this is
         * observable proof that the process-detach callback ran. */
        char suffix[48];
        char *sat = ascii_append(suffix, " proc_detach=");
        sat = ascii_append_int(sat, __atomic_load_n(&process_detaches, __ATOMIC_ACQUIRE));
        sat = ascii_append(sat, "\n");
        win_say_a(suffix);
    }
}

PIMAGE_TLS_CALLBACK tls_callbacks[] = {tls_callback, 0};

struct tw_tls_directory {
    unsigned long long start;
    unsigned long long end;
    unsigned long long index;
    unsigned long long callbacks;
    unsigned int zero_fill;
    unsigned int characteristics;
};

struct tw_tls_directory _tls_used = {
    (unsigned long long)&_tls_start,
    (unsigned long long)&_tls_end,
    (unsigned long long)&_tls_index,
    (unsigned long long)tls_callbacks,
    0,
    0,
};

__asm__(
    ".section .tls,\"dw\"\n"
    ".globl _tls_start\n"
    "_tls_start: .byte 0\n"
    ".globl _tls_value\n"
    ".globl tls_value\n"
    ".align 4\n"
    "_tls_value:\n"
    "tls_value: .long 1234\n"
    ".globl _tls_callback_seen\n"
    ".globl tls_callback_seen\n"
    ".align 4\n"
    "_tls_callback_seen:\n"
    "tls_callback_seen: .long 0\n"
    ".globl _tls_end\n"
    "_tls_end: .byte 0\n"
    ".text\n");

struct thread_arg {
    int index;
};

static DWORD WINAPI thread_main(LPVOID argument)
{
    struct thread_arg *arg = (struct thread_arg *)argument;
    int index = arg->index;
    unsigned long long teb = read_teb_self();
    unsigned long long slots = read_tls_array();
    teb_selves[index] = teb;
    tls_arrays[index] = slots;
    int template = tls_value;
    int callback = tls_callback_seen;
    int expected = 0x2000 + index;

    tls_value = expected;
    int written = tls_value;
    seen[index] = written;
    __atomic_add_fetch(&thread_starts, 1, __ATOMIC_SEQ_CST);

    while (!__atomic_load_n(&release_threads, __ATOMIC_ACQUIRE)) {
        Sleep(1);
    }

    int after = tls_value;
    if (template == 1234 && callback == 2 && written == expected && after == expected) {
        __atomic_add_fetch(&thread_passes, 1, __ATOMIC_SEQ_CST);
    }
    return (DWORD)after;
}

void entry(void)
{
    struct thread_arg args[2] = {{0}, {1}};
    HANDLE threads[2] = {0, 0};
    DWORD ids[2] = {0, 0};
    int main_value = 0x1111;

    tls_value = main_value;
    main_teb_self = read_teb_self();
    main_tls_array = read_tls_array();
    for (int i = 0; i < 2; i++) {
        threads[i] = CreateThread(0, 0, thread_main, &args[i], 0, &ids[i]);
    }

    int created = threads[0] != 0 && threads[1] != 0;
    int waited_ms = 0;
    while (__atomic_load_n(&thread_starts, __ATOMIC_ACQUIRE) < 2 && waited_ms < 5000) {
        Sleep(1);
        waited_ms++;
    }

    int main_before = tls_value;
    int main_callback = tls_callback_seen;
    __atomic_store_n(&release_threads, 1, __ATOMIC_RELEASE);

    int waited = 0;
    for (int i = 0; i < 2; i++) {
        if (threads[i] && WaitForSingleObject(threads[i], 5000) == WAIT_OBJECT_0) {
            waited++;
        }
    }
    for (int i = 0; i < 2; i++) {
        if (threads[i]) {
            CloseHandle(threads[i]);
        }
    }

    int main_after = tls_value;
    int attaches = __atomic_load_n(&thread_attaches, __ATOMIC_ACQUIRE);
    int detaches = __atomic_load_n(&thread_detaches, __ATOMIC_ACQUIRE);
    int passes = __atomic_load_n(&thread_passes, __ATOMIC_ACQUIRE);
    int starts = __atomic_load_n(&thread_starts, __ATOMIC_ACQUIRE);
    int process_attach = __atomic_load_n(&process_attaches, __ATOMIC_ACQUIRE);
    int distinct_ids = ids[0] != 0 && ids[1] != 0 && ids[0] != ids[1];
    int distinct_tebs = main_teb_self != 0 && teb_selves[0] != 0 && teb_selves[1] != 0 &&
                        teb_selves[0] != main_teb_self && teb_selves[1] != main_teb_self &&
                        teb_selves[0] != teb_selves[1];
    int distinct_tls_arrays = main_tls_array != 0 && tls_arrays[0] != main_tls_array &&
                              tls_arrays[1] != main_tls_array && tls_arrays[0] != tls_arrays[1];

    int ok = created && starts == 2 && waited == 2 && passes == 2 && attaches == 2 && detaches == 2 &&
             process_attach == 1 && main_before == main_value && main_after == main_value && main_callback == 1 &&
             seen[0] == 0x2000 && seen[1] == 0x2001 && distinct_ids && distinct_tebs && distinct_tls_arrays;

    char output[256];
    char *at = output;
    at = ascii_append(at, "threads: created=");
    at = ascii_append_int(at, created);
    at = ascii_append(at, " started=");
    at = ascii_append_int(at, starts);
    at = ascii_append(at, " passed=");
    at = ascii_append_int(at, passes);
    at = ascii_append(at, " attach=");
    at = ascii_append_int(at, attaches);
    at = ascii_append(at, " detach=");
    at = ascii_append_int(at, detaches);
    at = ascii_append(at, " proc=");
    at = ascii_append_int(at, process_attach);
    at = ascii_append(at, " main=");
    at = ascii_append_int(at, main_after);
    at = ascii_append(at, " t1=");
    at = ascii_append_int(at, seen[0]);
    at = ascii_append(at, " t2=");
    at = ascii_append_int(at, seen[1]);
    at = ascii_append(at, " ids=");
    at = ascii_append_int(at, distinct_ids);
    at = ascii_append(at, " teb=");
    at = ascii_append_int(at, distinct_tebs && distinct_tls_arrays);
    (void)at;
    win_say_a(output);
    win_exit(ok ? 0 : 9);
}
