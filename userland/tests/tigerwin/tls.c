/*
 * TigerWin TLS acceptance fixture.
 *
 * A custom-entry PE32+ image with a real TLS directory: non-zero template
 * data, a TLS callback, and compiled `__thread` accesses that use the Windows
 * x64 GS:[0x58] index path. The runtime must have installed a genuine
 * IA32_GS_BASE before the callback runs. The entry point verifies the
 * callback's reason/template, the GS-visible TEB and TLS array, pointer
 * identity between &tls_value and the module's TLS block, and mutation
 * persistence across noinline reads.
 */
#include "common.h"

unsigned long _tls_index = 0;
extern __thread int tls_value;
extern char _tls_start, _tls_end;

static int callback_ran;
static int callback_reason;
static int callback_template;
static int callback_module;
static int callback_reserved;

static void NTAPI tls_callback(PVOID module, DWORD reason, PVOID reserved)
{
    if (reason == DLL_PROCESS_ATTACH) {
        callback_ran++;
        callback_reason = (int)reason;
        callback_module = module != 0;
        callback_reserved = reserved == 0;
        callback_template = tls_value;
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
    ".globl _tls_end\n"
    "_tls_end: .byte 0\n"
    ".text\n");

static __attribute__((noinline)) int tls_read(void)
{
    return tls_value;
}

static __attribute__((noinline)) void tls_write(int value)
{
    tls_value = value;
}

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

void entry(void)
{
    char output[256];
    char *at = output;
    int initial = tls_read();
    int *address = &tls_value;
    unsigned long long teb = read_teb_self();
    unsigned long long slots = read_tls_array();
    void **array = (void **)(uintptr_t)slots;
    int slot_template = -1;
    int address_ok = 0;
    if (array && array[_tls_index]) {
        slot_template = *(int *)((char *)array[_tls_index] + 4);
        address_ok = address == (int *)((char *)array[_tls_index] + 4);
    }
    tls_write(4321);
    int first = tls_read();
    tls_write(99);
    int second = tls_read();
    int ok = callback_ran == 1 && callback_reason == 1 && callback_template == 1234 && callback_module && callback_reserved &&
             initial == 1234 && slot_template == 1234 && address_ok && first == 4321 && second == 99 && teb != 0 && slots != 0;
    at = ascii_append(at, "tls: cb=");
    at = ascii_append_int(at, callback_ran);
    at = ascii_append(at, " reason=");
    at = ascii_append_int(at, callback_reason);
    at = ascii_append(at, " template=");
    at = ascii_append_int(at, callback_template);
    at = ascii_append(at, " initial=");
    at = ascii_append_int(at, initial);
    at = ascii_append(at, " slot=");
    at = ascii_append_int(at, slot_template);
    at = ascii_append(at, " addr=");
    at = ascii_append_int(at, address_ok);
    at = ascii_append(at, " first=");
    at = ascii_append_int(at, first);
    at = ascii_append(at, " second=");
    at = ascii_append_int(at, second);
    at = ascii_append(at, " gs=");
    at = ascii_append_int(at, teb != 0 && slots != 0);
    at = ascii_append(at, "\n");
    (void)at;
    win_say_a(output);
    win_exit(ok ? 0 : 9);
}
