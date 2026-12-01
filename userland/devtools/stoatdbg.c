/*
 * stoatdbg: a Ring 3 instruction-level debugger for StoatOS.
 *
 * It can only debug a program it started itself with TRACE_SPAWN; the kernel
 * records that relationship when the child is created. There is no attach.
 * Commands:
 *
 *   run                     start the program and stop before its first instruction
 *   break NAME|0xADDRESS    install a software breakpoint (stopped target only)
 *   continue                resume
 *   stepi                   execute one instruction
 *   registers               print the stopped register file
 *   backtrace               walk the x86-64 frame-pointer chain
 *   memory 0xADDR [len]     inspect present target pages
 *   quit                    kill a live target and exit
 *
 * Symbol breakpoints use the ELF .symtab that TinyCC emits by default. There is
 * no DWARF consumer: source-line breakpoints and local variables are not
 * available, and this program does not invent them. Backtraces are explicitly a
 * frame-pointer walk, not a DWARF unwind.
 */
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <stoat/debug.h>
#include <stoat/syscall.h>
#include <stoat/stoat.h>
#include <unistd.h>

#define MAX_SYMBOLS 16384
#define MAX_LINE 512
#define MAX_FRAMES 16
#define MAX_BREAKS 32

extern char **environ;

static unsigned char *elf_image;
static size_t elf_size;
struct symbol {
    const char *name;
    uint64_t value;
    uint64_t size;
};
static struct symbol symbols[MAX_SYMBOLS];
static int symbol_count;
static int stripped;

static int alive;
static pid_t target;
static struct stoat_trace_stop stop;

static uint16_t le16(size_t at)
{
    uint16_t value;
    memcpy(&value, elf_image + at, sizeof value);
    return value;
}

static uint32_t le32(size_t at)
{
    uint32_t value;
    memcpy(&value, elf_image + at, sizeof value);
    return value;
}

static uint64_t le64(size_t at)
{
    uint64_t value;
    memcpy(&value, elf_image + at, sizeof value);
    return value;
}

static int load_symbols(const char *path)
{
    FILE *file = fopen(path, "rb");
    if (!file) {
        return -1;
    }
    if (fseek(file, 0, SEEK_END) != 0) {
        fclose(file);
        return -1;
    }
    long length = ftell(file);
    if (length <= 0 || length > 32 * 1024 * 1024) {
        fclose(file);
        errno = ENOEXEC;
        return -1;
    }
    rewind(file);
    elf_image = malloc((size_t)length);
    if (!elf_image) {
        fclose(file);
        return -1;
    }
    if (fread(elf_image, 1, (size_t)length, file) != (size_t)length) {
        fclose(file);
        free(elf_image);
        elf_image = NULL;
        return -1;
    }
    fclose(file);
    elf_size = (size_t)length;
    if (elf_size < 64 || memcmp(elf_image, "\177ELF\002\001\001", 7) != 0) {
        errno = ENOEXEC;
        return -1;
    }
    uint64_t section_table = le64(0x28);
    uint16_t entry_size = le16(0x3a);
    uint16_t section_count = le16(0x3c);
    if (entry_size < 64 || section_count == 0 || section_table + (uint64_t)entry_size * section_count > elf_size) {
        stripped = 1;
        return 0;
    }
    for (uint16_t index = 0; index < section_count; index++) {
        size_t header = (size_t)section_table + (size_t)index * entry_size;
        if (le32(header + 4) != 2) { /* SHT_SYMTAB */
            continue;
        }
        uint32_t string_section = le32(header + 40); /* sh_link, not sh_offset */
        if (string_section >= section_count) {
            continue;
        }
        size_t strings_header = (size_t)section_table + (size_t)string_section * entry_size;
        uint64_t strings_at = le64(strings_header + 24);
        uint64_t strings_size = le64(strings_header + 32);
        uint64_t table_at = le64(header + 24);
        uint64_t table_size = le64(header + 32);
        uint64_t symbol_size = le64(header + 56);
        if (symbol_size < 24 || strings_at + strings_size > elf_size || table_at + table_size > elf_size) {
            continue;
        }
        size_t count = (size_t)(table_size / symbol_size);
        for (size_t entry = 1; entry < count && symbol_count < MAX_SYMBOLS; entry++) {
            size_t at = (size_t)table_at + entry * (size_t)symbol_size;
            uint32_t name_at = le32(at);
            unsigned info = elf_image[at + 4];
            uint16_t section = le16(at + 6);
            uint64_t value = le64(at + 8);
            uint64_t size = le64(at + 16);
            unsigned type = info & 0x0f;
            // TinyCC emits STT_NOTYPE for some symbols; both it and STT_FUNC
            // name a real address, and the kernel still validates the page.
            if ((type != 0 && type != 2) || section == 0 || value == 0 || name_at >= strings_size) {
                continue;
            }
            const char *name = (const char *)elf_image + strings_at + name_at;
            if (!*name || strchr(name, '.')) {
                continue;
            }
            symbols[symbol_count].name = name;
            symbols[symbol_count].value = value;
            symbols[symbol_count].size = size;
            symbol_count++;
        }
    }
    if (symbol_count == 0) {
        stripped = 1;
    }
    return 0;
}

static const struct symbol *find_symbol(const char *name)
{
    for (int index = 0; index < symbol_count; index++) {
        if (strcmp(symbols[index].name, name) == 0) {
            return &symbols[index];
        }
    }
    return NULL;
}

static const char *symbol_for(uint64_t address)
{
    const struct symbol *best = NULL;
    for (int index = 0; index < symbol_count; index++) {
        const struct symbol *candidate = &symbols[index];
        if (candidate->value <= address && (best == NULL || candidate->value > best->value)) {
            best = candidate;
        }
    }
    if (best && (best->size == 0 || address < best->value + best->size)) {
        return best->name;
    }
    return NULL;
}

static int trace_error(long result, const char *what)
{
    if (result < 0) {
        errno = (int)-result;
        fprintf(stderr, "stoatdbg: %s: %s\n", what, strerror(errno));
        return -1;
    }
    return 0;
}

static const char *signal_name(uint64_t signal)
{
    switch (signal) {
    case 4: return "SIGILL";
    case 5: return "SIGTRAP";
    case 6: return "SIGABRT";
    case 8: return "SIGFPE";
    case 9: return "SIGKILL";
    case 11: return "SIGSEGV";
    case 13: return "SIGPIPE";
    case 15: return "SIGTERM";
    default: return "signal";
    }
}

static void report_stop(void)
{
    switch (stop.event) {
    case STOAT_TRACE_EVENT_INITIAL:
        printf("stopped at entry: RIP=0x%llx (no instruction executed)\n", (unsigned long long)stop.rip);
        break;
    case STOAT_TRACE_EVENT_BREAKPOINT:
        printf("breakpoint at 0x%llx%s%s\n", (unsigned long long)stop.rip,
               symbol_for(stop.rip) ? " in " : "", symbol_for(stop.rip) ? symbol_for(stop.rip) : "");
        break;
    case STOAT_TRACE_EVENT_STEP:
        printf("step completed: RIP=0x%llx\n", (unsigned long long)stop.rip);
        break;
    case STOAT_TRACE_EVENT_FAULT:
        printf("fault: %s (%llu) vector=%llu at 0x%llx RIP=0x%llx error=0x%llx\n",
               signal_name(stop.signal), (unsigned long long)stop.signal,
               (unsigned long long)stop.vector, (unsigned long long)stop.fault_addr,
               (unsigned long long)stop.rip, (unsigned long long)stop.error);
        if (stop.vector == 14 && stop.fault_addr < 4096) {
            printf("hint: address is in the first page (null-pointer dereference)\n");
        }
        break;
    case STOAT_TRACE_EVENT_EXIT:
        if (WIFEXITED((int)stop.status)) {
            printf("process %llu exited with status %d\n", (unsigned long long)stop.pid,
                   WEXITSTATUS((int)stop.status));
        } else if (WIFSIGNALED((int)stop.status)) {
            printf("process %llu ended by %s (%d)\n", (unsigned long long)stop.pid,
                   signal_name((uint64_t)WTERMSIG((int)stop.status)), WTERMSIG((int)stop.status));
        } else {
            printf("process %llu wait status 0x%llx\n", (unsigned long long)stop.pid,
                   (unsigned long long)stop.status);
        }
        break;
    default:
        printf("stop event %llu RIP=0x%llx\n", (unsigned long long)stop.event,
               (unsigned long long)stop.rip);
        break;
    }
}

static int wait_stop(void)
{
    for (;;) {
        long result = stoat_syscall(STOAT_SYS_TRACE_WAIT, target, (long)&stop, sizeof stop, 0);
        if (result == -4) { /* EINTR */
            continue;
        }
        if (trace_error(result, "wait") != 0) {
            alive = 0;
            return -1;
        }
        if (stop.event == STOAT_TRACE_EVENT_EXIT) {
            alive = 0;
        }
        report_stop();
        return 0;
    }
}

static int start(const char *path, char **arguments)
{
    pid_t child = stoat_trace_spawn(path, arguments, environ, NULL);
    if (child < 0) {
        perror("stoatdbg: trace spawn");
        return -1;
    }
    target = child;
    alive = 1;
    printf("started PID %d: %s\n", (int)child, path);
    return wait_stop();
}

static int read_registers(struct stoat_trace_regs *registers)
{
    if (!alive) {
        printf("the target is not stopped; start it with run\n");
        return -1;
    }
    long result = stoat_syscall(STOAT_SYS_TRACE_GETREGS, target, (long)registers, sizeof *registers, 0);
    return trace_error(result, "registers");
}

static int command_break(const char *argument)
{
    if (!alive) {
        printf("run the program before setting a breakpoint\n");
        return -1;
    }
    if (!argument || !*argument) {
        printf("usage: break <function|0xADDRESS>\n");
        return -1;
    }
    uint64_t address;
    if (strncmp(argument, "0x", 2) == 0 || strncmp(argument, "0X", 2) == 0) {
        char *end = NULL;
        address = strtoull(argument, &end, 16);
        if (!end || *end) {
            printf("break: invalid address %s\n", argument);
            return -1;
        }
    } else {
        const struct symbol *symbol = find_symbol(argument);
        if (!symbol) {
            if (stripped) {
                printf("break: %s has no symbol table; use an address (break 0x400123)\n", argument);
            } else {
                printf("break: no function named %s in the symbol table\n", argument);
            }
            return -1;
        }
        address = symbol->value;
    }
    long result = stoat_syscall(STOAT_SYS_TRACE_BREAK, target, (long)address, STOAT_TRACE_BREAK_SET, 0);
    if (trace_error(result, "break") != 0) {
        return -1;
    }
    printf("breakpoint %d at 0x%llx%s%s\n", 1, (unsigned long long)address,
           symbol_for(address) ? " in " : "", symbol_for(address) ? symbol_for(address) : "");
    return 0;
}

static int command_clear(const char *argument)
{
    if (!alive) {
        printf("run the program before clearing a breakpoint\n");
        return -1;
    }
    if (!argument || !*argument) {
        printf("usage: clear <function|0xADDRESS>\n");
        return -1;
    }
    uint64_t address;
    if (strncmp(argument, "0x", 2) == 0 || strncmp(argument, "0X", 2) == 0) {
        char *end = NULL;
        address = strtoull(argument, &end, 16);
        if (!end || *end) {
            printf("clear: invalid address %s\n", argument);
            return -1;
        }
    } else {
        const struct symbol *symbol = find_symbol(argument);
        if (!symbol) {
            printf("clear: no function named %s in the symbol table\n", argument);
            return -1;
        }
        address = symbol->value;
    }
    long result = stoat_syscall(STOAT_SYS_TRACE_BREAK, target, (long)address, STOAT_TRACE_BREAK_CLEAR, 0);
    if (trace_error(result, "clear") != 0) {
        return -1;
    }
    printf("cleared breakpoint at 0x%llx\n", (unsigned long long)address);
    return 0;
}

static int command_continue(void)
{
    if (!alive) {
        printf("the target is not running\n");
        return -1;
    }
    long result = stoat_syscall(STOAT_SYS_TRACE_CONTINUE, target, 0, 0, 0);
    if (trace_error(result, "continue") != 0) {
        return -1;
    }
    return wait_stop();
}

static int command_step(void)
{
    if (!alive) {
        printf("the target is not running\n");
        return -1;
    }
    long result = stoat_syscall(STOAT_SYS_TRACE_STEP, target, 0, 0, 0);
    if (trace_error(result, "stepi") != 0) {
        return -1;
    }
    return wait_stop();
}

static int command_registers(void)
{
    struct stoat_trace_regs registers;
    if (read_registers(&registers) != 0) {
        return -1;
    }
    printf("rax 0x%016llx  rbx 0x%016llx  rcx 0x%016llx\n",
           (unsigned long long)registers.rax, (unsigned long long)registers.rbx,
           (unsigned long long)registers.rcx);
    printf("rdx 0x%016llx  rsi 0x%016llx  rdi 0x%016llx\n",
           (unsigned long long)registers.rdx, (unsigned long long)registers.rsi,
           (unsigned long long)registers.rdi);
    printf("rbp 0x%016llx  rsp 0x%016llx  r8  0x%016llx\n",
           (unsigned long long)registers.rbp, (unsigned long long)registers.rsp,
           (unsigned long long)registers.r8);
    printf("r9  0x%016llx  r10 0x%016llx  r11 0x%016llx\n",
           (unsigned long long)registers.r9, (unsigned long long)registers.r10,
           (unsigned long long)registers.r11);
    printf("r12 0x%016llx  r13 0x%016llx  r14 0x%016llx\n",
           (unsigned long long)registers.r12, (unsigned long long)registers.r13,
           (unsigned long long)registers.r14);
    printf("r15 0x%016llx  rip 0x%016llx  flags 0x%016llx\n",
           (unsigned long long)registers.r15, (unsigned long long)registers.rip,
           (unsigned long long)registers.rflags);
    printf("cs 0x%04llx  ss 0x%04llx  fs_base 0x%016llx\n",
           (unsigned long long)registers.cs, (unsigned long long)registers.ss,
           (unsigned long long)registers.fs_base);
    if (stop.event == STOAT_TRACE_EVENT_FAULT) {
        printf("fault vector %llu at 0x%llx (error 0x%llx)\n",
               (unsigned long long)stop.vector, (unsigned long long)stop.fault_addr,
               (unsigned long long)stop.error);
    }
    return 0;
}

static int read_target(uint64_t address, void *buffer, size_t length)
{
    long result = stoat_syscall(STOAT_SYS_TRACE_READ_MEM, target, (long)address, (long)buffer, length);
    if (result < 0) {
        errno = (int)-result;
        return -1;
    }
    return 0;
}

static int command_backtrace(void)
{
    struct stoat_trace_regs registers;
    if (read_registers(&registers) != 0) {
        return -1;
    }
    uint64_t frame = registers.rbp;
    uint64_t rip = registers.rip;
    for (int depth = 0; depth < MAX_FRAMES; depth++) {
        const char *name = symbol_for(rip);
        printf("#%-2d 0x%016llx  %s\n", depth, (unsigned long long)rip, name ? name : "?");
        if (frame < 0x10000 || frame > 0x00007ffffffff000ULL) {
            break;
        }
        uint64_t words[2];
        if (read_target(frame, words, sizeof words) != 0) {
            printf("backtrace: frame 0x%llx is not readable; stopping the frame-pointer walk\n",
                   (unsigned long long)frame);
            break;
        }
        if (words[0] <= frame || words[1] < 0x10000) {
            break;
        }
        frame = words[0];
        rip = words[1];
    }
    printf("(frame-pointer walk only; no DWARF unwind information is available)\n");
    return 0;
}

static int command_memory(const char *argument)
{
    char *end = NULL;
    if (!argument || !*argument) {
        printf("usage: memory 0xADDRESS [length]\n");
        return -1;
    }
    uint64_t address = strtoull(argument, &end, 0);
    if (!end || (*end && *end != ' ')) {
        printf("memory: invalid address\n");
        return -1;
    }
    while (*end == ' ') {
        end++;
    }
    size_t length = *end ? (size_t)strtoul(end, NULL, 0) : 64;
    if (length == 0 || length > 256) {
        printf("memory: length must be 1..256 bytes\n");
        return -1;
    }
    unsigned char bytes[256];
    if (read_target(address, bytes, length) != 0) {
        perror("memory");
        return -1;
    }
    for (size_t base = 0; base < length; base += 16) {
        printf("%016llx  ", (unsigned long long)(address + base));
        for (size_t index = 0; index < 16; index++) {
            if (base + index < length) {
                printf("%02x ", bytes[base + index]);
            } else {
                printf("   ");
            }
        }
        printf(" |");
        for (size_t index = 0; index < 16 && base + index < length; index++) {
            unsigned char value = bytes[base + index];
            putchar(value >= 32 && value < 127 ? value : '.');
        }
        printf("|\n");
    }
    return 0;
}

static void usage(const char *program)
{
    printf("usage: %s PROGRAM [arguments...]\n", program);
    printf("       %s --batch SCRIPT PROGRAM [arguments...]\n", program);
    printf("Starts PROGRAM as a traced child and reads commands from stdin.\n");
    printf("Batch mode reads the same commands from SCRIPT and exits nonzero on failure.\n");
    printf("Commands: run, break NAME|0xADDR, clear NAME|0xADDR, continue,\n");
    printf("          stepi, registers, backtrace, memory 0xADDR [len], help, quit\n");
}

static int command_help(void)
{
    printf("run                     start the program, stopped at its entry point\n");
    printf("break NAME|0xADDRESS    set a software breakpoint (target stopped)\n");
    printf("clear NAME|0xADDRESS    remove a software breakpoint\n");
    printf("continue                resume until a stop or exit\n");
    printf("stepi                   execute one instruction\n");
    printf("registers               show the stopped register file\n");
    printf("backtrace               frame-pointer walk with symbol names\n");
    printf("memory 0xADDR [len]     inspect present target memory (max 256 bytes)\n");
    printf("quit                    kill a live target and exit\n");
    printf("Symbols come from the ELF .symtab. TinyCC emits no DWARF: source-line\n");
    printf("breakpoints and local variables are not available.\n");
    return 0;
}

int main(int argc, char **argv)
{
    int first = 1;
    const char *batch = NULL;
    if (argc >= 4 && strcmp(argv[1], "--batch") == 0) {
        batch = argv[2];
        first = 3;
    }
    if (argc <= first) {
        usage(argv[0]);
        return 2;
    }
    const char *program = argv[first];
    if (load_symbols(program) != 0) {
        fprintf(stderr, "stoatdbg: cannot read %s: %s\n", program, strerror(errno));
        return 1;
    }
    printf("StoatDbg: %s (%d symbols%s)\n", program, symbol_count,
           stripped ? ", stripped - address breakpoints only" : "");
    printf("Type help for commands. The program is not running until you type run.\n");
    if (batch && !freopen(batch, "r", stdin)) {
        fprintf(stderr, "stoatdbg: cannot open batch file %s: %s\n", batch, strerror(errno));
        return 1;
    }
    int failures = 0;
    char line[MAX_LINE];
    for (;;) {
        printf("(tdbg) ");
        fflush(stdout);
        if (!fgets(line, sizeof line, stdin)) {
            break;
        }
        size_t length = strlen(line);
        while (length > 0 && (line[length - 1] == '\n' || line[length - 1] == '\r')) {
            line[--length] = 0;
        }
        char *command = line;
        while (*command == ' ' || *command == '\t') {
            command++;
        }
        char *argument = command;
        while (*argument && *argument != ' ' && *argument != '\t') {
            argument++;
        }
        if (*argument) {
            *argument++ = 0;
            while (*argument == ' ' || *argument == '\t') {
                argument++;
            }
        }
        if (!*command) {
            continue;
        }
        if (strcmp(command, "run") == 0) {
            if (alive) {
                printf("the target is already running\n");
                continue;
            }
            if (start(program, &argv[first]) != 0) {
                failures++;
            }
        } else if (strcmp(command, "break") == 0) {
            if (command_break(argument) != 0) failures++;
        } else if (strcmp(command, "clear") == 0 || strcmp(command, "delete") == 0) {
            if (command_clear(argument) != 0) failures++;
        } else if (strcmp(command, "continue") == 0 || strcmp(command, "c") == 0) {
            if (command_continue() != 0) failures++;
        } else if (strcmp(command, "stepi") == 0 || strcmp(command, "si") == 0) {
            if (command_step() != 0) failures++;
        } else if (strcmp(command, "registers") == 0 || strcmp(command, "regs") == 0) {
            if (command_registers() != 0) failures++;
        } else if (strcmp(command, "backtrace") == 0 || strcmp(command, "bt") == 0) {
            if (command_backtrace() != 0) failures++;
        } else if (strcmp(command, "memory") == 0 || strcmp(command, "x") == 0) {
            if (command_memory(argument) != 0) failures++;
        } else if (strcmp(command, "help") == 0) {
            command_help();
        } else if (strcmp(command, "quit") == 0 || strcmp(command, "q") == 0) {
            if (alive) {
                long result = stoat_syscall(STOAT_SYS_TRACE_KILL, target, 0, 0, 0);
                trace_error(result, "kill");
                printf("killed PID %d\n", (int)target);
                /* Collect the exit so the kernel can reclaim the process. */
                struct stoat_trace_stop final_stop;
                for (;;) {
                    long waited = stoat_syscall(STOAT_SYS_TRACE_WAIT, target, (long)&final_stop,
                                                sizeof final_stop, 0);
                    if (waited == -4) {
                        continue;
                    }
                    break;
                }
            }
            return failures ? 1 : 0;
        } else {
            printf("unknown command %s; type help\n", command);
            failures++;
        }
    }
    if (alive) {
        long result = stoat_syscall(STOAT_SYS_TRACE_KILL, target, 0, 0, 0);
        trace_error(result, "kill");
    }
    return failures ? 1 : 0;
}
