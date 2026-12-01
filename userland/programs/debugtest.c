/*
 * debugtest: in-guest acceptance for the ABI 1.20 tracing interface.
 *
 * The host never drives these checks: this program is a Ring 3 process that
 * starts real traced children and reads the kernel's stop records. It checks
 * initial stop, a software breakpoint found through the target's ELF .symtab,
 * registers, target memory, single-stepping, a normal exit status, a real #PF
 * with its fault address, refusal of an unauthorized operation, and ordinary
 * execution outside the tracer. Every result is printed as
 * `debugflow: PASS <name>` or `debugflow: FAIL <name>: <reason>`.
 */
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <stoat/debug.h>
#include <stoat/syscall.h>
#include <stoat/stoat.h>
#include <unistd.h>

extern char **environ;

#define TARGET "/bin/c-debugtarget.elf"

static int passed;
static int failed;

static void check(const char *name, int ok, const char *detail)
{
    if (ok) {
        printf("debugflow: PASS %s\n", name);
        passed++;
    } else {
        printf("debugflow: FAIL %s: %s\n", name, detail && *detail ? detail : "check failed");
        failed++;
    }
    fflush(stdout);
}

static uint16_t le16(const unsigned char *at)
{
    return (uint16_t)(at[0] | (uint16_t)at[1] << 8);
}

static uint32_t le32(const unsigned char *at)
{
    return (uint32_t)at[0] | (uint32_t)at[1] << 8 | (uint32_t)at[2] << 16 | (uint32_t)at[3] << 24;
}

static uint64_t le64(const unsigned char *at)
{
    return (uint64_t)le32(at) | (uint64_t)le32(at + 4) << 32;
}

/* Minimal ET_EXEC .symtab lookup: enough to name a function in the target,
 * with the same honest limits as stoatdbg (no DWARF, no source lines). */
static uint64_t symbol_address(const char *path, const char *wanted)
{
    FILE *file = fopen(path, "rb");
    if (!file) {
        return 0;
    }
    fseek(file, 0, SEEK_END);
    long length = ftell(file);
    rewind(file);
    if (length < 64 || length > 32 * 1024 * 1024) {
        fclose(file);
        return 0;
    }
    unsigned char *image = malloc((size_t)length);
    if (!image || fread(image, 1, (size_t)length, file) != (size_t)length) {
        fclose(file);
        free(image);
        return 0;
    }
    fclose(file);
    uint64_t found = 0;
    uint64_t sections = le64(image + 0x28);
    uint16_t entry_size = le16(image + 0x3a);
    uint16_t count = le16(image + 0x3c);
    if (entry_size >= 64 && sections + (uint64_t)entry_size * count <= (uint64_t)length) {
        for (uint16_t index = 0; index < count && !found; index++) {
            const unsigned char *header = image + sections + (size_t)index * entry_size;
            if (le32(header + 4) != 2) {
                continue;
            }
            /* ELF64 section header: sh_offset is +24, sh_size +32, and the
             * symbol table's string-table section index is sh_link (+40). */
            uint64_t table = le64(header + 24);
            uint64_t table_size = le64(header + 32);
            uint32_t strings_index = le32(header + 40);
            if (strings_index >= count) {
                continue;
            }
            const unsigned char *string_header = image + sections + (size_t)strings_index * entry_size;
            uint64_t string_at = le64(string_header + 24);
            uint64_t string_size = le64(string_header + 32);
            uint64_t symbol_size = le64(header + 56);
            if (symbol_size < 24 || table + table_size > (uint64_t)length || string_at + string_size > (uint64_t)length) {
                continue;
            }
            for (uint64_t offset = symbol_size; offset + 24 <= table_size; offset += symbol_size) {
                const unsigned char *symbol = image + table + offset;
                uint32_t name_at = le32(symbol);
                if (name_at >= string_size) {
                    continue;
                }
                const char *name = (const char *)image + string_at + name_at;
                if (strcmp(name, wanted) == 0) {
                    found = le64(symbol + 8);
                    break;
                }
            }
        }
    }
    free(image);
    return found;
}

static int trace(long number, long a, long b, long c, long d)
{
    return (int)stoat_syscall(number, a, b, c, d);
}

static int wait_stop(pid_t pid, struct stoat_trace_stop *stop)
{
    long result = stoat_syscall(STOAT_SYS_TRACE_WAIT, pid, (long)stop, sizeof *stop, 0);
    if (result == -EINTR) {
        return wait_stop(pid, stop);
    }
    return (int)result;
}

static pid_t spawn_target(char *const arguments[])
{
    return stoat_trace_spawn(TARGET, arguments, environ, NULL);
}

static int status_exit_code(uint64_t status)
{
    return WIFEXITED((int)status) ? WEXITSTATUS((int)status) : -1;
}

static void normal_path(void)
{
    char *break_argv[] = { (char *)TARGET, NULL };
    pid_t pid = spawn_target(break_argv);
    if (pid < 0) {
        check("trace-spawn", 0, strerror(errno));
        return;
    }
    check("trace-spawn-returns-child", pid > 0, "no pid");

    struct stoat_trace_stop stop;
    int result = wait_stop(pid, &stop);
    check("initial-stop", result == 0 && stop.event == STOAT_TRACE_EVENT_INITIAL && stop.pid == (uint64_t)pid && stop.rip != 0,
          "no initial stop record");

    struct stoat_trace_regs registers;
    result = trace(STOAT_SYS_TRACE_GETREGS, pid, (long)&registers, sizeof registers, 0);
    check("initial-registers", result == 0 && registers.rip == stop.rip && registers.rsp != 0, "register record mismatch");

    uint64_t entry = symbol_address(TARGET, "main");
    check("elf-symbol-address", entry != 0, "no .symtab entry for main");
    if (entry != 0) {
        result = trace(STOAT_SYS_TRACE_BREAK, pid, (long)entry, STOAT_TRACE_BREAK_SET, 0);
        check("breakpoint-set", result == 0, strerror(-result));
    }

    result = trace(STOAT_SYS_TRACE_CONTINUE, pid, 0, 0, 0);
    check("continue", result == 0, strerror(-result));
    result = wait_stop(pid, &stop);
    char detail[160];
    snprintf(detail, sizeof detail, "result=%d event=%llu rip=0x%llx expected=0x%llx",
             result, (unsigned long long)stop.event, (unsigned long long)stop.rip,
             (unsigned long long)entry);
    check("breakpoint-hit",
          result == 0 && stop.event == STOAT_TRACE_EVENT_BREAKPOINT && stop.rip == entry,
          result == 0 ? detail : strerror(-result));
    if (result == 0 && stop.event == STOAT_TRACE_EVENT_BREAKPOINT) {
        result = trace(STOAT_SYS_TRACE_GETREGS, pid, (long)&registers, sizeof registers, 0);
        check("breakpoint-registers", result == 0 && registers.rip == entry, "RIP is not at the breakpoint");
        unsigned char bytes[16];
        result = trace(STOAT_SYS_TRACE_READ_MEM, pid, (long)registers.rsp, (long)bytes, sizeof bytes);
        check("target-memory-read", result == (int)sizeof bytes, "stack memory was not readable");
        result = trace(STOAT_SYS_TRACE_BREAK, pid, (long)entry, STOAT_TRACE_BREAK_CLEAR, 0);
        check("breakpoint-clear", result == 0, strerror(-result));
    }

    result = trace(STOAT_SYS_TRACE_STEP, pid, 0, 0, 0);
    check("step-request", result == 0, strerror(-result));
    uint64_t before_rip = stop.rip;
    result = wait_stop(pid, &stop);
    check("step-completed", result == 0 && stop.event == STOAT_TRACE_EVENT_STEP && stop.rip != before_rip,
          result == 0 ? "step did not advance RIP" : strerror(-result));

    result = trace(STOAT_SYS_TRACE_CONTINUE, pid, 0, 0, 0);
    check("continue-to-exit", result == 0, strerror(-result));
    result = wait_stop(pid, &stop);
    check("normal-exit-record",
          result == 0 && stop.event == STOAT_TRACE_EVENT_EXIT && status_exit_code(stop.status) == 0,
          result == 0 ? "exit status was not 0" : strerror(-result));

    /* A stopped target is gone from the scheduler and its breakpoint bytes were
     * restored; a second continue must be refused, not read freed state. */
    result = trace(STOAT_SYS_TRACE_CONTINUE, pid, 0, 0, 0);
    check("dead-target-refused", result < 0, "continue on a dead target was accepted");
    result = trace(STOAT_SYS_TRACE_BREAK, getpid(), (long)entry, STOAT_TRACE_BREAK_SET, 0);
    check("unauthorized-trace-refused", result < 0, "the test traced an unrelated process");
}

static void fault_path(void)
{
    char *crash_argv[] = { (char *)TARGET, (char *)"0", NULL };
    pid_t pid = spawn_target(crash_argv);
    check("crash-target-spawn", pid > 0, strerror(errno));
    if (pid < 0) {
        return;
    }
    struct stoat_trace_stop stop;
    int initial = wait_stop(pid, &stop);
    check("crash-initial-stop", initial == 0 && stop.event == STOAT_TRACE_EVENT_INITIAL, "no initial record");
    if (initial != 0) {
        return;
    }
    int result = trace(STOAT_SYS_TRACE_CONTINUE, pid, 0, 0, 0);
    check("crash-continue", result == 0, strerror(-result));
    if (result != 0) {
        return;
    }
    result = wait_stop(pid, &stop);
    check("fault-stop",
          result == 0 && stop.event == STOAT_TRACE_EVENT_FAULT && stop.vector == 14 && stop.signal == 11 && stop.fault_addr < 4096,
          result == 0 ? "the null dereference did not produce a #PF stop" : strerror(-result));
    if (result == 0) {
        struct stoat_trace_regs registers;
        result = trace(STOAT_SYS_TRACE_GETREGS, pid, (long)&registers, sizeof registers, 0);
        check("fault-registers", result == 0 && registers.rip == stop.rip && registers.vector == 14,
              "fault register record mismatch");
    }
    result = trace(STOAT_SYS_TRACE_KILL, pid, 0, 0, 0);
    check("kill", result == 0, strerror(-result));
    result = wait_stop(pid, &stop);
    check("kill-exit-record", result == 0 && stop.event == STOAT_TRACE_EVENT_EXIT && WIFSIGNALED((int)stop.status),
          "the killed target did not report a signal exit");
}

static void ordinary_execution(void)
{
    char *arguments[] = { (char *)TARGET, NULL };
    pid_t pid = stoat_spawnv(TARGET, arguments, environ, NULL, NULL, 0);
    check("ordinary-spawn", pid > 0, strerror(errno));
    if (pid < 0) {
        return;
    }
    int status = 0;
    while (waitpid(pid, &status, 0) < 0) {
        if (errno != EINTR) {
            check("ordinary-wait", 0, strerror(errno));
            return;
        }
    }
    check("ordinary-execution-unaffected", WIFEXITED(status) && WEXITSTATUS(status) == 0,
          "the untraced target did not exit normally");
}

int main(void)
{
    /* The target is a file in the read-only image, not a host injection. */
    struct stat info;
    check("target-present", stat(TARGET, &info) == 0, TARGET " is missing");
    normal_path();
    fault_path();
    ordinary_execution();
    printf("debugflow: SUMMARY pass=%d fail=%d\n", passed, failed);
    printf("debugflow: DONE\n");
    fflush(stdout);
    return failed == 0 ? 0 : 1;
}
