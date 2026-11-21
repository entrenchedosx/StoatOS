/*
 * In-OS C development acceptance test (Project TigerForge, phase 37).
 *
 * Started by the kernel at boot from /etc/startup-apps in a dedicated
 * validation image. It performs the whole developer workflow *inside TigerOS*:
 *
 *   boot 1: create a C source under /home, compile it with /usr/bin/cc (the
 *           genuine TinyCC port), inspect the ELF, run it as a separate Ring 3
 *           process, check its stdout and exit status, reject invalid C, build
 *           a program from two sources, build through separate objects, and
 *           compile a program that uses the heap, files, argv and libm;
 *   boot 2: after a hard power-off, reopen the persisted source, modify it,
 *           recompile and check the new behaviour and the old binary.
 *
 * Every check prints `devflow: PASS <name>` or `devflow: FAIL <name>: reason`.
 * The host harness (`cargo xtask devflow`) reads the serial log; it does not
 * compile anything for these checks.
 */
// tiger-stack: 384
#include <errno.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <tiger/tiger.h>
#include <unistd.h>

#define PROJECT "/home/tiger/Projects/hello"
#define COMPILER "/usr/bin/cc"
#define MARKER PROJECT "/.boot1"

static int passed, failed;

static void report(const char *name, int ok, const char *format, ...)
{
    if (ok) {
        printf("devflow: PASS %s\n", name);
        passed++;
        return;
    }
    char reason[400];
    va_list arguments;
    va_start(arguments, format);
    vsnprintf(reason, sizeof reason, format, arguments);
    va_end(arguments);
    printf("devflow: FAIL %s: %s\n", name, reason);
    failed++;
}

typedef struct {
    char text[8000];
    size_t length;
    int status;
    int spawn_errno;
} Capture;

static void drain(int fd, Capture *capture)
{
    char chunk[512];
    ssize_t n;
    while ((n = read(fd, chunk, sizeof chunk)) > 0) {
        size_t room = sizeof capture->text - 1 - capture->length;
        size_t keep = (size_t)n < room ? (size_t)n : room;
        memcpy(capture->text + capture->length, chunk, keep);
        capture->length += keep;
    }
    capture->text[capture->length] = 0;
}

/* Starts `path` as a separate process with standard output and error captured
 * through a pipe, and collects its exit status. */
static int run(const char *path, char *const arguments[], const char *cwd, Capture *capture)
{
    memset(capture, 0, sizeof *capture);
    capture->status = -1;
    int out[2];
    if (pipe(out) != 0) {
        capture->spawn_errno = errno;
        return -1;
    }
    struct tiger_fd_map map[2] = {{.child = 1, .parent = out[1]}, {.child = 2, .parent = out[1]}};
    char *const environment[] = {NULL};
    pid_t pid = tiger_spawnv(path, arguments, environment, cwd, map, 2);
    int saved = errno;
    close(out[1]);
    if (pid < 0) {
        close(out[0]);
        capture->spawn_errno = saved;
        return -1;
    }
    drain(out[0], capture);
    close(out[0]);
    int status = 0;
    if (waitpid(pid, &status, 0) != pid) {
        capture->spawn_errno = errno;
        return -1;
    }
    capture->status = WIFSIGNALED(status) ? 128 + WTERMSIG(status) : WEXITSTATUS(status);
    return 0;
}

static int write_text(const char *path, const char *text)
{
    int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC);
    if (fd < 0) {
        return -1;
    }
    size_t length = strlen(text);
    size_t written = 0;
    while (written < length) {
        ssize_t n = write(fd, text + written, length - written);
        if (n <= 0) {
            close(fd);
            return -1;
        }
        written += (size_t)n;
    }
    fsync(fd);
    close(fd);
    return 0;
}

static long read_text(const char *path, char *buffer, size_t capacity)
{
    int fd = open(path, O_RDONLY);
    if (fd < 0) {
        return -1;
    }
    long total = 0;
    for (;;) {
        long room = (long)capacity - 1 - total;
        if (room <= 0) {
            break;
        }
        ssize_t n = read(fd, buffer + total, (size_t)room);
        if (n < 0) {
            close(fd);
            return -1;
        }
        if (n == 0) {
            break;
        }
        total += n;
    }
    close(fd);
    buffer[total] = 0;
    return total;
}

static int file_exists(const char *path)
{
    struct stat info;
    return stat(path, &info) == 0;
}

static long file_size(const char *path)
{
    struct stat info;
    if (stat(path, &info) != 0) {
        return -1;
    }
    return (long)info.st_size;
}

static int has_elf_magic(const char *path)
{
    int fd = open(path, O_RDONLY);
    if (fd < 0) {
        return 0;
    }
    unsigned char magic[4] = {0, 0, 0, 0};
    long n = read(fd, magic, sizeof magic);
    close(fd);
    return n == 4 && magic[0] == 0x7f && magic[1] == 'E' && magic[2] == 'L' && magic[3] == 'F';
}

static unsigned long long read_le(const unsigned char *bytes, int count)
{
    unsigned long long value = 0;
    for (int i = count - 1; i >= 0; i--) {
        value = (value << 8) | bytes[i];
    }
    return value;
}

/* Prints the program headers of a produced image. The guest's own loader
 * decides whether an image is valid; when it refuses one, this is the evidence
 * needed to see which field the compiler got wrong. */
static void describe_elf(const char *path)
{
    static unsigned char image[256 * 1024];
    int fd = open(path, O_RDONLY);
    if (fd < 0) {
        printf("devflow: elf %s: cannot open (%d)\n", path, errno);
        return;
    }
    long size = 0;
    while (size < (long)sizeof image) {
        ssize_t n = read(fd, image + size, sizeof image - (size_t)size);
        if (n <= 0) {
            break;
        }
        size += n;
    }
    close(fd);
    if (size < 64) {
        printf("devflow: elf %s: %ld bytes, too short\n", path, size);
        return;
    }
    unsigned long long entry = read_le(image + 24, 8);
    unsigned long long phoff = read_le(image + 32, 8);
    unsigned long long shoff = read_le(image + 40, 8);
    unsigned phnum = (unsigned)read_le(image + 56, 2);
    unsigned shentsize = (unsigned)read_le(image + 58, 2);
    unsigned shnum = (unsigned)read_le(image + 60, 2);
    unsigned shstrndx = (unsigned)read_le(image + 62, 2);
    printf("devflow: elf class=%u osabi=%u type=%u machine=%u entry=%llx phnum=%u shnum=%u size=%ld\n", image[4],
           image[7], (unsigned)read_le(image + 16, 2), (unsigned)read_le(image + 18, 2), entry, phnum, shnum, size);
    unsigned long long entry_offset = 0;
    int have_entry_offset = 0;
    for (unsigned i = 0; i < phnum && phoff + (unsigned long long)(i + 1) * 56 <= (unsigned long long)size; i++) {
        const unsigned char *p = image + phoff + (unsigned long long)i * 56;
        unsigned long long offset = read_le(p + 8, 8), vaddr = read_le(p + 16, 8);
        unsigned long long filesz = read_le(p + 32, 8), memsz = read_le(p + 40, 8);
        printf("devflow: phdr %u type=%u flags=%u off=%llx vaddr=%llx filesz=%llu memsz=%llu align=%llu\n", i,
               (unsigned)read_le(p, 4), (unsigned)read_le(p + 4, 4), offset, vaddr, filesz, memsz,
               read_le(p + 48, 8));
        if ((unsigned)read_le(p, 4) == 1 && entry >= vaddr && entry < vaddr + memsz) {
            entry_offset = offset + entry - vaddr;
            have_entry_offset = 1;
        }
    }
    if (have_entry_offset && entry_offset + 128 <= (unsigned long long)size) {
        printf("devflow: entry bytes:");
        for (int i = 0; i < 128; i++) {
            printf(" %02x", image[entry_offset + (unsigned long long)i]);
        }
        printf("\n");
        /* Follow the first direct calls. TinyCC resolves external functions
         * through PLT stubs (`ff 25 disp32`); printing the stub and the GOT
         * word it reads shows whether a wild jump is an unset slot. */
        for (int i = 0; i + 5 <= 128; i++) {
            if (image[entry_offset + (unsigned long long)i] != 0xe8) {
                continue;
            }
            int relative = (int)(unsigned)read_le(image + entry_offset + (unsigned long long)i + 1, 4);
            unsigned long long target = entry + (unsigned long long)i + 5 + (long long)relative;
            printf("devflow: call %llx -> %llx bytes:", entry + (unsigned long long)i, target);
            unsigned long long target_offset = 0;
            int target_mapped = 0;
            for (unsigned p = 0; p < phnum; p++) {
                const unsigned char *ph = image + phoff + (unsigned long long)p * 56;
                unsigned long long vaddr = read_le(ph + 16, 8);
                if ((unsigned)read_le(ph, 4) == 1 && target >= vaddr && target < vaddr + read_le(ph + 32, 8)) {
                    target_offset = read_le(ph + 8, 8) + target - vaddr;
                    target_mapped = 1;
                }
            }
            if (!target_mapped || target_offset + 16 > (unsigned long long)size) {
                printf(" unmapped\n");
                continue;
            }
            for (int b = 0; b < 16; b++) {
                printf(" %02x", image[target_offset + (unsigned long long)b]);
            }
            if (image[target_offset] == 0xff && image[target_offset + 1] == 0x25) {
                int displacement = (int)(unsigned)read_le(image + target_offset + 2, 4);
                unsigned long long slot = target + 6 + (long long)displacement;
                unsigned long long slot_offset = 0;
                for (unsigned p = 0; p < phnum; p++) {
                    const unsigned char *ph = image + phoff + (unsigned long long)p * 56;
                    unsigned long long vaddr = read_le(ph + 16, 8);
                    if ((unsigned)read_le(ph, 4) == 1 && slot >= vaddr && slot < vaddr + read_le(ph + 32, 8)) {
                        slot_offset = read_le(ph + 8, 8) + slot - vaddr;
                    }
                }
                if (slot_offset + 8 <= (unsigned long long)size) {
                    printf(" slot %llx value %llx", slot, read_le(image + slot_offset, 8));
                } else {
                    printf(" slot %llx unmapped", slot);
                }
            }
            printf("\n");
        }
    }
    if (shoff == 0 || shentsize != 64 || shstrndx >= shnum) {
        return;
    }
    const unsigned char *shstr = image + shoff + (unsigned long long)shstrndx * 64;
    unsigned long long shstr_offset = read_le(shstr + 24, 8);
    unsigned long long symtab_offset = 0, symtab_size = 0, strtab_offset = 0;
    unsigned symtab_entsize = 24;
    for (unsigned i = 0; i < shnum && shoff + (unsigned long long)(i + 1) * 64 <= (unsigned long long)size; i++) {
        const unsigned char *s = image + shoff + (unsigned long long)i * 64;
        const char *name = (const char *)(image + shstr_offset + read_le(s, 4));
        if (strcmp(name, ".init_array") == 0 || strcmp(name, ".fini_array") == 0) {
            printf("devflow: %s addr=%llx off=%llx size=%llu entsize=%llu\n", name, read_le(s + 16, 8),
                   read_le(s + 24, 8), read_le(s + 32, 8), read_le(s + 56, 8));
        }
        if ((unsigned)read_le(s + 4, 4) == 2 && symtab_offset == 0) {
            symtab_offset = read_le(s + 24, 8);
            symtab_size = read_le(s + 32, 8);
            symtab_entsize = (unsigned)read_le(s + 56, 8);
            unsigned link = (unsigned)read_le(s + 40, 4);
            if (link < shnum) {
                strtab_offset = read_le(image + shoff + (unsigned long long)link * 64 + 24, 8);
            }
        }
    }
    if (symtab_offset == 0 || strtab_offset == 0 || symtab_entsize == 0) {
        return;
    }
    static const char *wanted[] = {"_start",       "__tiger_start",     "main",           "printf",
                                   "exit",         "__init_array_start", "__init_array_end", "__fini_array_start",
                                   "__fini_array_end"};
    for (unsigned long long i = 1; i * symtab_entsize < symtab_size; i++) {
        const unsigned char *sym = image + symtab_offset + i * symtab_entsize;
        const char *name = (const char *)(image + strtab_offset + read_le(sym, 4));
        for (unsigned w = 0; w < sizeof wanted / sizeof wanted[0]; w++) {
            if (strcmp(name, wanted[w]) == 0) {
                printf("devflow: sym %s value=%llx shndx=%u\n", name, read_le(sym + 8, 8),
                       (unsigned)read_le(sym + 6, 2));
            }
        }
    }
}

static int contains(const Capture *capture, const char *text)
{
    return strstr(capture->text, text) != NULL;
}

static void explain(const Capture *capture, char *buffer, size_t size)
{
    char first[160];
    size_t n = strcspn(capture->text, "\n");
    snprintf(first, sizeof first, "%.*s", (int)(n < 150 ? n : 150), capture->text);
    snprintf(buffer, size, "status=%d spawn_errno=%d output=[%s]", capture->status, capture->spawn_errno, first);
}

/* ---------------------------------------------------------------- sources */

static const char HELLO_V1[] =
    "#include <stdio.h>\n"
    "\n"
    "int main(void)\n"
    "{\n"
    "    printf(\"hello from tigeros c v1\\n\");\n"
    "    return 7;\n"
    "}\n";

static const char HELLO_V2[] =
    "#include <stdio.h>\n"
    "\n"
    "/* Edited inside TigerOS after a reboot. */\n"
    "int main(void)\n"
    "{\n"
    "    printf(\"hello from tigeros c v2\\n\");\n"
    "    return 3;\n"
    "}\n";

static const char BROKEN_C[] =
    "#include <stdio.h>\n"
    "\n"
    "int main(void)\n"
    "{\n"
    "    return 0\n"
    "}\n";

static const char MATHLIB_C[] =
    "int tiger_add(int a, int b)\n"
    "{\n"
    "    return a + b;\n"
    "}\n"
    "\n"
    "int tiger_mul(int a, int b)\n"
    "{\n"
    "    return a * b;\n"
    "}\n";

static const char MULTI_MAIN_C[] =
    "#include <stdio.h>\n"
    "\n"
    "extern int tiger_add(int a, int b);\n"
    "extern int tiger_mul(int a, int b);\n"
    "\n"
    "int main(void)\n"
    "{\n"
    "    printf(\"multi %d %d\\n\", tiger_add(20, 22), tiger_mul(6, 7));\n"
    "    return 0;\n"
    "}\n";

static const char LAB_C[] =
    "#include <stdio.h>\n"
    "#include <stdlib.h>\n"
    "#include <string.h>\n"
    "\n"
    "int main(int argc, char **argv)\n"
    "{\n"
    "    if (argc != 2) {\n"
    "        fprintf(stderr, \"lab: expected one argument\\n\");\n"
    "        return 2;\n"
    "    }\n"
    "    char *block = malloc(4096);\n"
    "    if (block == NULL)\n"
    "        return 3;\n"
    "    memset(block, 'A', 4095);\n"
    "    block[4095] = '\\0';\n"
    "    FILE *file = fopen(\"/home/tiger/Projects/hello/lab.txt\", \"w\");\n"
    "    if (file == NULL) {\n"
    "        free(block);\n"
    "        return 4;\n"
    "    }\n"
    "    fprintf(file, \"argv=%s len=%d\\n\", argv[1], (int)strlen(block));\n"
    "    fclose(file);\n"
    "    file = fopen(\"/home/tiger/Projects/hello/lab.txt\", \"r\");\n"
    "    if (file == NULL) {\n"
    "        free(block);\n"
    "        return 5;\n"
    "    }\n"
    "    char line[128];\n"
    "    if (fgets(line, sizeof line, file) == NULL) {\n"
    "        fclose(file);\n"
    "        free(block);\n"
    "        return 6;\n"
    "    }\n"
    "    fclose(file);\n"
    "    if (strncmp(line, \"argv=forge\", 10) != 0) {\n"
    "        free(block);\n"
    "        return 7;\n"
    "    }\n"
    "    printf(\"lab ok %s %d\\n\", argv[1], (int)strlen(block));\n"
    "    free(block);\n"
    "    return 0;\n"
    "}\n";

static const char MATH_C[] =
    "#include <math.h>\n"
    "#include <stdio.h>\n"
    "\n"
    "int main(void)\n"
    "{\n"
    "    double root = sqrt(9.0);\n"
    "    printf(\"math %.1f\\n\", root);\n"
    "    return root == 3.0 ? 0 : 1;\n"
    "}\n";

/* ---------------------------------------------------------------- helpers */

static int compile(const char *cwd, Capture *capture, char *const arguments[])
{
    char *argv[10];
    int count = 0;
    argv[count++] = (char *)COMPILER;
    for (int i = 0; arguments[i] && count < 9; i++) {
        argv[count++] = arguments[i];
    }
    argv[count] = NULL;
    int result = run(COMPILER, argv, cwd, capture);
    /* The full text is evidence: a one-line summary hides the include path or
     * linker message that explains a failure. */
    if (capture->status != 0 || capture->length != 0) {
        printf("devflow: compiler-output status=%d: %s", capture->status, capture->text);
        if (capture->text[0] && capture->text[strlen(capture->text) - 1] != '\n') {
            printf("\n");
        }
    }
    return result;
}

/* ---------------------------------------------------------------- boot 1 */

static void prepare_project(void)
{
    mkdir("/home/tiger/Projects", 0755);
    mkdir(PROJECT, 0755);
}

static void test_toolchain_present(void)
{
    report("compiler-present", file_exists(COMPILER) && file_exists("/usr/bin/tcc"),
           "/usr/bin/cc or /usr/bin/tcc is missing");
    report("sdk-headers-present", file_exists("/usr/include/stdio.h") && file_exists("/usr/include/stdlib.h"),
           "the SDK headers are not installed");
    report("sdk-libraries-present", file_exists("/usr/lib/libc.a") && file_exists("/usr/lib/libtcc1.a") &&
                                         file_exists("/usr/lib/crt1.o"),
           "libc.a, libtcc1.a or crt1.o is missing");

    Capture version;
    char *argv[] = {"-v", NULL};
    int started = compile(PROJECT, &version, argv) == 0;
    report("compiler-version", started && contains(&version, "0.9.27"), "the compiler did not report its version: [%s]",
           version.text);
}

static void test_hello(void)
{
    report("hello-source-written", write_text(PROJECT "/hello.c", HELLO_V1) == 0, "cannot write hello.c: %d", errno);

    Capture compiler;
    char *arguments[] = {"-g", "-o", "hello.elf", "hello.c", NULL};
    int started = compile(PROJECT, &compiler, arguments) == 0;
    char why[300];
    explain(&compiler, why, sizeof why);
    report("hello-compiled", started && compiler.status == 0, "%s", why);
    report("hello-elf-produced", file_exists(PROJECT "/hello.elf") && file_size(PROJECT "/hello.elf") > 0 &&
                                     has_elf_magic(PROJECT "/hello.elf"),
           "hello.elf is missing, too small or not an ELF image (size %ld)", file_size(PROJECT "/hello.elf"));

    Capture program;
    char *program_argv[] = {PROJECT "/hello.elf", NULL};
    int ran = run(PROJECT "/hello.elf", program_argv, PROJECT, &program) == 0;
    explain(&program, why, sizeof why);
    if (!ran || program.status != 7) {
        describe_elf(PROJECT "/hello.elf");
    }
    report("hello-executed", ran, "the new ELF could not be started: %s", why);
    report("hello-stdout", ran && strcmp(program.text, "hello from tigeros c v1\n") == 0, "stdout was [%s]", program.text);
    report("hello-exit-status", ran && program.status == 7, "the program exited %d, wanted 7", program.status);
}

static void test_invalid_c(void)
{
    write_text(PROJECT "/broken.c", BROKEN_C);
    unlink(PROJECT "/broken.elf");
    Capture compiler;
    char *arguments[] = {"-o", "broken.elf", "broken.c", NULL};
    int started = compile(PROJECT, &compiler, arguments) == 0;
    report("invalid-c-rejected", started && compiler.status != 0, "the compiler accepted invalid C (status %d)",
           compiler.status);
    report("invalid-c-diagnostic", contains(&compiler, "error"), "no diagnostic mentioned an error: [%s]",
           compiler.text);
    report("invalid-c-no-output", !file_exists(PROJECT "/broken.elf"), "an output file was produced for invalid C");
}

static void test_multi_source(void)
{
    write_text(PROJECT "/mathlib.c", MATHLIB_C);
    write_text(PROJECT "/main.c", MULTI_MAIN_C);
    Capture compiler;
    char *arguments[] = {"mathlib.c", "main.c", "-o", "multi.elf", NULL};
    int started = compile(PROJECT, &compiler, arguments) == 0;
    char why[300];
    explain(&compiler, why, sizeof why);
    report("multi-source-compiled", started && compiler.status == 0 && file_exists(PROJECT "/multi.elf"), "%s", why);

    Capture program;
    char *program_argv[] = {PROJECT "/multi.elf", NULL};
    int ran = run(PROJECT "/multi.elf", program_argv, PROJECT, &program) == 0;
    explain(&program, why, sizeof why);
    report("multi-source-executed", ran && program.status == 0 && strcmp(program.text, "multi 42 42\n") == 0,
           "status=%d output=[%s]", program.status, program.text);
}

static void test_separate_objects(void)
{
    Capture object1, object2, linker;
    char *args1[] = {"-c", "mathlib.c", "-o", "mathlib.o", NULL};
    char *args2[] = {"-c", "main.c", "-o", "main.o", NULL};
    char *args3[] = {"mathlib.o", "main.o", "-o", "separate.elf", NULL};
    int compiled = compile(PROJECT, &object1, args1) == 0 && object1.status == 0 &&
                   compile(PROJECT, &object2, args2) == 0 && object2.status == 0 &&
                   file_exists(PROJECT "/mathlib.o") && file_exists(PROJECT "/main.o");
    report("separate-objects-compiled", compiled, "cc -c failed: [%s] [%s]", object1.text, object2.text);
    int linked = compiled && compile(PROJECT, &linker, args3) == 0 && linker.status == 0;
    char why[300];
    explain(&linker, why, sizeof why);
    report("separate-objects-linked", linked && file_exists(PROJECT "/separate.elf"), "%s", why);

    Capture program;
    char *program_argv[] = {PROJECT "/separate.elf", NULL};
    int ran = run(PROJECT "/separate.elf", program_argv, PROJECT, &program) == 0;
    report("separate-objects-executed", ran && program.status == 0 && strcmp(program.text, "multi 42 42\n") == 0,
           "status=%d output=[%s]", program.status, program.text);
}

static void test_library_program(void)
{
    write_text(PROJECT "/math.c", MATH_C);
    Capture compiler;
    char *arguments[] = {"math.c", "-o", "math.elf", "-lm", NULL};
    int started = compile(PROJECT, &compiler, arguments) == 0;
    char why[300];
    explain(&compiler, why, sizeof why);
    report("libm-compiled", started && compiler.status == 0 && file_exists(PROJECT "/math.elf"), "%s", why);
    Capture program;
    char *program_argv[] = {PROJECT "/math.elf", NULL};
    int ran = run(PROJECT "/math.elf", program_argv, PROJECT, &program) == 0;
    report("libm-executed", ran && program.status == 0 && strcmp(program.text, "math 3.0\n") == 0,
           "status=%d output=[%s]", program.status, program.text);
}

static void test_program_with_heap_files_argv(void)
{
    write_text(PROJECT "/lab.c", LAB_C);
    Capture compiler;
    char *arguments[] = {"lab.c", "-o", "lab.elf", NULL};
    int started = compile(PROJECT, &compiler, arguments) == 0;
    char why[300];
    explain(&compiler, why, sizeof why);
    report("lab-compiled", started && compiler.status == 0, "%s", why);

    unlink(PROJECT "/lab.txt");
    Capture program;
    char *program_argv[] = {PROJECT "/lab.elf", "forge", NULL};
    int ran = run(PROJECT "/lab.elf", program_argv, PROJECT, &program) == 0;
    explain(&program, why, sizeof why);
    report("lab-executed", ran && program.status == 0 && strcmp(program.text, "lab ok forge 4095\n") == 0,
           "%s", why);
    report("lab-file-written", file_exists(PROJECT "/lab.txt") && file_size(PROJECT "/lab.txt") > 0,
           "lab.txt is missing");

    /* The same program without its argument must fail through its own error
     * path, not crash. */
    Capture misuse;
    char *misuse_argv[] = {PROJECT "/lab.elf", NULL};
    int misuse_ran = run(PROJECT "/lab.elf", misuse_argv, PROJECT, &misuse) == 0;
    if (!misuse_ran || misuse.status != 2) {
        describe_elf(PROJECT "/lab.elf");
    }
    report("lab-argument-error", misuse_ran && misuse.status == 2 && contains(&misuse, "expected one argument"),
           "status=%d output=[%s]", misuse.status, misuse.text);
}

static void test_source_persistence(void)
{
    char text[1024];
    long size = read_text(PROJECT "/hello.c", text, sizeof text);
    report("source-persisted", size == (long)strlen(HELLO_V1) && strcmp(text, HELLO_V1) == 0,
           "hello.c did not read back exactly (%ld bytes)", size);
    /* Flush the filesystem before the host powers the machine off hard. */
    tiger_syscall(TIGER_SYS_SYNC_38, 0, 0, 0, 0);
}

static void phase_one(void)
{
    printf("devflow: phase 1 (create, compile, run)\n");
    prepare_project();
    test_toolchain_present();
    test_hello();
    test_invalid_c();
    test_multi_source();
    test_separate_objects();
    test_library_program();
    test_program_with_heap_files_argv();
    write_text(MARKER, "compiled and ran hello.c on boot 1\n");
    test_source_persistence();
}

/* ---------------------------------------------------------------- boot 2 */

static void phase_two(void)
{
    printf("devflow: phase 2 (reopen, modify, recompile after reboot)\n");
    char text[1024];
    long size = read_text(PROJECT "/hello.c", text, sizeof text);
    report("source-survived-reboot", size == (long)strlen(HELLO_V1) && strcmp(text, HELLO_V1) == 0,
           "hello.c after reboot was %ld bytes and did not match the original", size);

    report("source-modified", write_text(PROJECT "/hello.c", HELLO_V2) == 0, "cannot rewrite hello.c");

    Capture compiler;
    char *arguments[] = {"hello.c", "-o", "hello2.elf", NULL};
    int started = compile(PROJECT, &compiler, arguments) == 0;
    char why[300];
    explain(&compiler, why, sizeof why);
    report("recompile-after-reboot", started && compiler.status == 0 && file_exists(PROJECT "/hello2.elf"), "%s", why);

    Capture program;
    char *program_argv[] = {PROJECT "/hello2.elf", NULL};
    int ran = run(PROJECT "/hello2.elf", program_argv, PROJECT, &program) == 0;
    explain(&program, why, sizeof why);
    report("new-binary-executed", ran, "%s", why);
    report("new-behaviour", ran && program.status == 3 && strcmp(program.text, "hello from tigeros c v2\n") == 0,
           "status=%d output=[%s]", program.status, program.text);

    Capture old;
    char *old_argv[] = {PROJECT "/hello.elf", NULL};
    int old_ran = run(PROJECT "/hello.elf", old_argv, PROJECT, &old) == 0;
    report("old-binary-retained", old_ran && old.status == 7 && strcmp(old.text, "hello from tigeros c v1\n") == 0,
           "the binary from boot 1 changed or vanished: status=%d output=[%s]", old.status, old.text);
    tiger_syscall(TIGER_SYS_SYNC_38, 0, 0, 0, 0);
}

int main(void)
{
    printf("devflow: START pid=%d\n", getpid());
    if (file_exists(MARKER)) {
        phase_two();
    } else {
        phase_one();
    }
    printf("devflow: SUMMARY pass=%d fail=%d\n", passed, failed);
    printf("devflow: DONE\n");
    return failed == 0 ? 0 : 1;
}
