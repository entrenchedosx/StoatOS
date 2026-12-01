/*
 * stoatbuild: the StoatOS-native project builder.
 *
 * This is explicitly a StoatOS project manifest, not GNU Make. It implements
 * the concrete workflow a C project needs on this system:
 *
 *   Stoatfile:
 *     output build/sum
 *     sources src/main.c src/sum.c
 *     include include
 *     cflags -O0 -g
 *     ldflags
 *     runargs
 *
 *   stoatbuild build [directory]    compile changed sources to objects, link
 *   stoatbuild clean [directory]    remove build products and state
 *   stoatbuild rebuild [directory]  clean then build
 *   stoatbuild run [directory]      build, then execute the output
 *
 * Incremental correctness uses content hashes, not timestamps: StoatOS's VFS
 * has no mtime yet. Every source is hashed together with all project headers
 * and the compiler flags, so a header change rebuilds the objects that include
 * it (conservatively, all of them). A successful build records those hashes in
 * build/.stoatbuild.state; a failed compile never updates the state, so the
 * next build retries instead of treating a missing or stale object as current.
 *
 * Objects are compiled separately with `cc -c` and then linked, so a syntax
 * error in one source does not pretend the whole build succeeded, and the
 * linker sees real object files. Commands and exit statuses are real
 * Ring 3 processes; this program contains no compiler.
 */
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <stoat/stoat.h>
#include <unistd.h>

extern char **environ;

#define MAX_SOURCES 64
#define MAX_HEADERS 128
#define MAX_WORDS 32
#define PATH_MAX 512
#define WORD_MAX 192

static char project_root[PATH_MAX];
static char output[PATH_MAX] = "build/app";
static char sources[MAX_SOURCES][PATH_MAX];
static int source_count;
static char includes[16][PATH_MAX];
static int include_count;
static char cflags[MAX_WORDS][WORD_MAX];
static int cflag_count;
static int debug_symbols;
static char ldflags[MAX_WORDS][WORD_MAX];
static int ldflag_count;
static char runargs[16][WORD_MAX];
static int runarg_count;
static char headers[MAX_HEADERS][PATH_MAX];
static int header_count;

struct object_state {
    char path[PATH_MAX];
    uint64_t hash;
};
static struct object_state states[MAX_SOURCES];
static int state_count;
static uint64_t stored_project;

static void fail(const char *message)
{
    fprintf(stderr, "stoatbuild: %s\n", message);
}

static int split_words(char *line, char *words[], int capacity)
{
    int count = 0;
    char *at = line;
    while (*at) {
        while (*at == ' ' || *at == '\t') {
            at++;
        }
        if (!*at) {
            break;
        }
        if (count >= capacity) {
            return capacity + 1;
        }
        words[count++] = at;
        while (*at && *at != ' ' && *at != '\t') {
            at++;
        }
        if (*at) {
            *at++ = 0;
        }
    }
    return count;
}

static void copy_word(char *destination, const char *source)
{
    size_t length = strlen(source);
    if (length >= PATH_MAX) {
        length = PATH_MAX - 1;
    }
    memcpy(destination, source, length);
    destination[length] = 0;
}

static int parse_project(void)
{
    FILE *file = fopen("Stoatfile", "r");
    if (!file && errno == ENOENT)
        file = fopen("Tigerfile", "r");
    if (!file) {
        fail("no Stoatfile in this directory (expected output/sources/include/cflags/ldflags)");
        return -1;
    }
    char line[1024];
    int number = 0;
    while (fgets(line, sizeof line, file)) {
        number++;
        char *comment = strchr(line, '#');
        if (comment) {
            *comment = 0;
        }
        size_t length = strlen(line);
        while (length > 0 && (line[length - 1] == '\n' || line[length - 1] == '\r' || line[length - 1] == ' ')) {
            line[--length] = 0;
        }
        char *at = line;
        while (*at == ' ' || *at == '\t') {
            at++;
        }
        if (!*at) {
            continue;
        }
        char *words[MAX_WORDS];
        int count = split_words(at, words, MAX_WORDS);
        if (count == 0) {
            continue;
        }
        if (count > MAX_WORDS) {
            fprintf(stderr, "stoatbuild: Stoatfile:%d: too many words\n", number);
            fclose(file);
            return -1;
        }
        const char *directive = words[0];
        if (strcmp(directive, "sources") == 0 || strcmp(directive, "source") == 0) {
            for (int index = 1; index < count; index++) {
                if (source_count >= MAX_SOURCES) {
                    fprintf(stderr, "stoatbuild: Stoatfile:%d: at most %d sources\n", number, MAX_SOURCES);
                    fclose(file);
                    return -1;
                }
                copy_word(sources[source_count++], words[index]);
            }
        } else if (strcmp(directive, "output") == 0) {
            if (count != 2) {
                fprintf(stderr, "stoatbuild: Stoatfile:%d: output takes one path\n", number);
                fclose(file);
                return -1;
            }
            copy_word(output, words[1]);
        } else if (strcmp(directive, "include") == 0) {
            for (int index = 1; index < count; index++) {
                if (include_count >= 16) {
                    fprintf(stderr, "stoatbuild: Stoatfile:%d: at most 16 include directories\n", number);
                    fclose(file);
                    return -1;
                }
                copy_word(includes[include_count++], words[index]);
            }
        } else if (strcmp(directive, "cflags") == 0) {
            for (int index = 1; index < count; index++) {
                if (cflag_count >= MAX_WORDS) {
                    fprintf(stderr, "stoatbuild: Stoatfile:%d: too many cflags\n", number);
                    fclose(file);
                    return -1;
                }
                copy_word(cflags[cflag_count++], words[index]);
                if (strcmp(words[index], "-g") == 0) {
                    debug_symbols = 1;
                }
            }
        } else if (strcmp(directive, "ldflags") == 0) {
            for (int index = 1; index < count; index++) {
                if (ldflag_count >= MAX_WORDS) {
                    fprintf(stderr, "stoatbuild: Stoatfile:%d: too many ldflags\n", number);
                    fclose(file);
                    return -1;
                }
                copy_word(ldflags[ldflag_count++], words[index]);
            }
        } else if (strcmp(directive, "runargs") == 0) {
            for (int index = 1; index < count; index++) {
                if (runarg_count >= 16) {
                    fprintf(stderr, "stoatbuild: Stoatfile:%d: too many runargs\n", number);
                    fclose(file);
                    return -1;
                }
                copy_word(runargs[runarg_count++], words[index]);
            }
        } else if (strcmp(directive, "headers") == 0) {
            for (int index = 1; index < count; index++) {
                if (header_count >= MAX_HEADERS) {
                    fprintf(stderr, "stoatbuild: Stoatfile:%d: too many headers\n", number);
                    fclose(file);
                    return -1;
                }
                copy_word(headers[header_count++], words[index]);
            }
        } else {
            fprintf(stderr, "stoatbuild: Stoatfile:%d: unknown directive %s\n", number, directive);
            fclose(file);
            return -1;
        }
    }
    fclose(file);
    if (source_count == 0) {
        fail("Stoatfile lists no sources");
        return -1;
    }
    return 0;
}

static int make_dirs(const char *path)
{
    char buffer[PATH_MAX];
    copy_word(buffer, path);
    for (char *at = buffer + 1; *at; at++) {
        if (*at != '/') {
            continue;
        }
        *at = 0;
        if (mkdir(buffer, 0777) != 0 && errno != EEXIST) {
            return -1;
        }
        *at = '/';
    }
    if (mkdir(buffer, 0777) != 0 && errno != EEXIST) {
        return -1;
    }
    return 0;
}

static uint64_t hash_bytes(uint64_t hash, const void *data, size_t length)
{
    const unsigned char *bytes = data;
    for (size_t index = 0; index < length; index++) {
        hash ^= bytes[index];
        hash *= 1099511628211ULL;
    }
    return hash;
}

static int hash_file(const char *path, uint64_t *result)
{
    FILE *file = fopen(path, "rb");
    if (!file) {
        return -1;
    }
    uint64_t hash = 1469598103934665603ULL;
    unsigned char buffer[4096];
    size_t count;
    while ((count = fread(buffer, 1, sizeof buffer, file)) > 0) {
        hash = hash_bytes(hash, buffer, count);
    }
    if (ferror(file)) {
        fclose(file);
        return -1;
    }
    fclose(file);
    *result = hash ? hash : 1;
    return 0;
}

static int join_path(char *destination, const char *directory, const char *name)
{
    int written = snprintf(destination, PATH_MAX, "%s/%s", directory, name);
    return written > 0 && written < PATH_MAX ? 0 : -1;
}

static void scan_headers(const char *relative)
{
    DIR *directory = opendir(relative[0] ? relative : ".");
    if (!directory) {
        return;
    }
    struct dirent *entry;
    while ((entry = readdir(directory)) != NULL) {
        if (strcmp(entry->d_name, ".") == 0 || strcmp(entry->d_name, "..") == 0) {
            continue;
        }
        if (strcmp(entry->d_name, "build") == 0 || entry->d_name[0] == '.') {
            continue;
        }
        char path[PATH_MAX];
        if (relative[0]) {
            if (join_path(path, relative, entry->d_name) != 0) {
                continue;
            }
        } else {
            copy_word(path, entry->d_name);
        }
        struct stat info;
        if (stat(path, &info) != 0) {
            continue;
        }
        if (S_ISDIR(info.st_mode)) {
            scan_headers(path);
        } else if (entry->d_type == DT_REG || S_ISREG(info.st_mode)) {
            size_t length = strlen(path);
            if (length > 2 && strcmp(path + length - 2, ".h") == 0 && header_count < MAX_HEADERS) {
                copy_word(headers[header_count++], path);
            }
        }
    }
    closedir(directory);
}

static void object_path_for(const char *source, char *object)
{
    char stem[PATH_MAX];
    copy_word(stem, source);
    size_t length = strlen(stem);
    if (length > 2 && strcmp(stem + length - 2, ".c") == 0) {
        stem[length - 2] = 0;
    }
    for (char *at = stem; *at; at++) {
        if (*at == '/' || *at == '\\') {
            *at = '_';
        }
    }
    snprintf(object, PATH_MAX, "build/obj/%s.o", stem);
}

static uint64_t flags_hash(void)
{
    uint64_t hash = 1469598103934665603ULL;
    for (int index = 0; index < cflag_count; index++) {
        hash = hash_bytes(hash, cflags[index], strlen(cflags[index]) + 1);
    }
    for (int index = 0; index < include_count; index++) {
        hash = hash_bytes(hash, includes[index], strlen(includes[index]) + 1);
    }
    return hash;
}

static uint64_t headers_hash(void)
{
    uint64_t hash = 1469598103934665603ULL;
    for (int index = 0; index < header_count; index++) {
        uint64_t file_hash = 0;
        if (hash_file(headers[index], &file_hash) == 0) {
            hash = hash_bytes(hash, headers[index], strlen(headers[index]) + 1);
            hash = hash_bytes(hash, &file_hash, sizeof file_hash);
        }
    }
    return hash;
}

static uint64_t source_hash(const char *source, uint64_t flags, uint64_t headers_digest)
{
    uint64_t file_hash = 0;
    if (hash_file(source, &file_hash) != 0) {
        file_hash = 0xdeadbeefULL;
    }
    uint64_t hash = 1469598103934665603ULL;
    hash = hash_bytes(hash, source, strlen(source) + 1);
    hash = hash_bytes(hash, &file_hash, sizeof file_hash);
    hash = hash_bytes(hash, &flags, sizeof flags);
    hash = hash_bytes(hash, &headers_digest, sizeof headers_digest);
    return hash;
}

static int load_state(void)
{
    FILE *file = fopen("build/.stoatbuild.state", "r");
    if (!file) {
        return 0;
    }
    char line[PATH_MAX + 64];
    while (fgets(line, sizeof line, file)) {
        char name[PATH_MAX];
        unsigned long long value;
        if (sscanf(line, "project %llx", &value) == 1) {
            stored_project = value;
        } else if (sscanf(line, "obj %llx %511s", &value, name) == 2 && state_count < MAX_SOURCES) {
            copy_word(states[state_count].path, name);
            states[state_count].hash = value;
            state_count++;
        }
    }
    fclose(file);
    return 0;
}

static uint64_t state_for(const char *object)
{
    for (int index = 0; index < state_count; index++) {
        if (strcmp(states[index].path, object) == 0) {
            return states[index].hash;
        }
    }
    return 0;
}

static void save_state(uint64_t project, uint64_t hashes[])
{
    FILE *file = fopen("build/.stoatbuild.state", "w");
    if (!file) {
        fprintf(stderr, "stoatbuild: cannot write build/.stoatbuild.state: %s\n", strerror(errno));
        return;
    }
    fprintf(file, "project %llx\n", (unsigned long long)project);
    for (int index = 0; index < source_count; index++) {
        char object[PATH_MAX];
        object_path_for(sources[index], object);
        fprintf(file, "obj %llx %s\n", (unsigned long long)hashes[index], object);
    }
    fclose(file);
}

static int run_process(char **arguments)
{
    pid_t child = stoat_spawnv(arguments[0], arguments, environ, NULL, NULL, 0);
    if (child < 0) {
        perror("stoatbuild: spawn");
        return 127;
    }
    int status = 0;
    while (waitpid(child, &status, 0) < 0) {
        if (errno != EINTR) {
            perror("stoatbuild: wait");
            return 127;
        }
    }
    if (WIFEXITED(status)) {
        return WEXITSTATUS(status);
    }
    if (WIFSIGNALED(status)) {
        fprintf(stderr, "stoatbuild: %s ended by signal %d\n", arguments[0], WTERMSIG(status));
        return 128 + WTERMSIG(status);
    }
    return 127;
}

static void print_command(char **arguments)
{
    printf("[cc]");
    for (int index = 1; arguments[index]; index++) {
        printf(" %s", arguments[index]);
    }
    printf("\n");
    fflush(stdout);
}

static const char *compiler_path(void)
{
    const char *environment = getenv("STOATDEV_CC");
    if (environment && *environment) {
        return environment;
    }
    const char *installed = "/home/stoat/Applications/stoatdev/bin/cc";
    struct stat info;
    if (stat(installed, &info) == 0) {
        return installed;
    }
    return "/usr/bin/cc";
}

static int compile_one(const char *source, const char *object)
{
    char *arguments[16 + MAX_WORDS + 48];
    int count = 0;
    arguments[count++] = (char *)compiler_path();
    arguments[count++] = "-c";
    arguments[count++] = (char *)source;
    arguments[count++] = "-o";
    arguments[count++] = (char *)object;
    for (int index = 0; index < cflag_count; index++) {
        arguments[count++] = cflags[index];
    }
    for (int index = 0; index < include_count; index++) {
        arguments[count++] = "-I";
        arguments[count++] = includes[index];
    }
    arguments[count] = NULL;
    print_command(arguments);
    int status = run_process(arguments);
    if (status != 0) {
        fprintf(stderr, "stoatbuild: compile failed for %s (status %d)\n", source, status);
        return status;
    }
    return 0;
}

static int link_output(char objects[][PATH_MAX])
{
    char *arguments[8 + MAX_SOURCES + MAX_WORDS];
    int count = 0;
    arguments[count++] = (char *)compiler_path();
    if (debug_symbols) {
        // The compile step already had -g. TinyCC strips executables by default,
        // so the link must also be asked for debug symbols or .symtab disappears.
        arguments[count++] = "-g";
    }
    arguments[count++] = "-o";
    arguments[count++] = output;
    for (int index = 0; index < source_count; index++) {
        arguments[count++] = objects[index];
    }
    for (int index = 0; index < ldflag_count; index++) {
        arguments[count++] = ldflags[index];
    }
    arguments[count] = NULL;
    print_command(arguments);
    int status = run_process(arguments);
    if (status != 0) {
        fprintf(stderr, "stoatbuild: link failed (status %d)\n", status);
        return status;
    }
    return 0;
}

static uint64_t read_le64(const unsigned char *at)
{
    uint64_t value = 0;
    for (int index = 7; index >= 0; index--) {
        value = (value << 8) | at[index];
    }
    return value;
}

static unsigned read_le32(const unsigned char *at)
{
    return (unsigned)at[0] | ((unsigned)at[1] << 8) | ((unsigned)at[2] << 16) | ((unsigned)at[3] << 24);
}

/* Reports whether the linked executable really has a symbol table. A build
   with -g must preserve it; TinyCC otherwise strips executables by default. */
static void report_symbols(void)
{
    FILE *file = fopen(output, "rb");
    unsigned char header[64];
    if (!file || fread(header, 1, sizeof header, file) != sizeof header || memcmp(header, "\177ELF", 4) != 0) {
        if (file) fclose(file);
        printf("stoatbuild: symbols=unreadable\n");
        return;
    }
    if (fseek(file, (long)read_le64(header + 0x28), SEEK_SET) != 0) {
        fclose(file);
        printf("stoatbuild: symbols=unreadable\n");
        return;
    }
    unsigned count = 0;
    unsigned symbol_entry = 0;
    unsigned symbol_size = 0;
    unsigned symbol_at = 0;
    unsigned strings_at = 0;
    unsigned strings_size = 0;
    unsigned sections = header[0x3c] | ((unsigned)header[0x3d] << 8);
    unsigned entry = header[0x3a] | ((unsigned)header[0x3b] << 8);
    for (unsigned index = 0; index < sections && entry >= 64; index++) {
        unsigned char section[64];
        if (fseek(file, (long)(read_le64(header + 0x28) + (uint64_t)index * entry), SEEK_SET) != 0 ||
            fread(section, 1, sizeof section, file) != sizeof section) {
            break;
        }
        if (read_le32(section + 4) == 2) { /* SHT_SYMTAB */
            symbol_size = read_le32(section + 32);
            symbol_entry = read_le32(section + 56);
            symbol_at = read_le32(section + 24);
            unsigned strings = read_le32(section + 40);
            if (strings < sections) {
                unsigned char strings_header[64];
                if (fseek(file, (long)(read_le64(header + 0x28) + (uint64_t)strings * entry), SEEK_SET) == 0 &&
                    fread(strings_header, 1, sizeof strings_header, file) == sizeof strings_header) {
                    strings_at = read_le32(strings_header + 24);
                    strings_size = read_le32(strings_header + 32);
                }
            }
            if (symbol_entry >= 24) count += symbol_size / symbol_entry;
        }
    }
    int main_symbol = 0;
    if (symbol_at && symbol_entry >= 24 && strings_at && strings_size) {
        for (unsigned index = 1; index < count; index++) {
            unsigned char symbol[24];
            if (fseek(file, (long)(symbol_at + (uint64_t)index * symbol_entry), SEEK_SET) != 0 ||
                fread(symbol, 1, sizeof symbol, file) != sizeof symbol) {
                break;
            }
            unsigned name_at = read_le32(symbol);
            if (name_at >= strings_size) continue;
            char name[64];
            if (fseek(file, (long)(strings_at + name_at), SEEK_SET) != 0 || !fgets(name, sizeof name, file)) continue;
            if (strcmp(name, "main") == 0) { main_symbol = 1; break; }
        }
    }
    fclose(file);
    printf("stoatbuild: symbols=%u main=%s\n", count, main_symbol ? "yes" : "no");
}

static int build_project(void)
{
    if (make_dirs("build/obj") != 0) {
        fprintf(stderr, "stoatbuild: cannot create build/obj: %s\n", strerror(errno));
        return 1;
    }
    // `output` may name a directory that does not exist yet. Create its parent
    // here rather than failing at link time with an opaque ENOENT.
    char output_parent[PATH_MAX];
    copy_word(output_parent, output);
    char *slash = strrchr(output_parent, '/');
    if (slash && slash != output_parent) {
        *slash = 0;
        if (make_dirs(output_parent) != 0) {
            fprintf(stderr, "stoatbuild: cannot create %s: %s\n", output_parent, strerror(errno));
            return 1;
        }
    }
    scan_headers("");
    load_state();
    uint64_t flags = flags_hash();
    uint64_t header_digest = headers_hash();
    uint64_t project = 1469598103934665603ULL;
    project = hash_bytes(project, output, strlen(output) + 1);
    project = hash_bytes(project, &flags, sizeof flags);
    project = hash_bytes(project, &header_digest, sizeof header_digest);
    for (int index = 0; index < ldflag_count; index++) {
        project = hash_bytes(project, ldflags[index], strlen(ldflags[index]) + 1);
    }

    char objects[MAX_SOURCES][PATH_MAX];
    uint64_t hashes[MAX_SOURCES];
    int compiled = 0;
    int failed = 0;
    for (int index = 0; index < source_count; index++) {
        object_path_for(sources[index], objects[index]);
        hashes[index] = source_hash(sources[index], flags, header_digest);
        project = hash_bytes(project, sources[index], strlen(sources[index]) + 1);
        project = hash_bytes(project, &hashes[index], sizeof hashes[index]);
        struct stat info;
        int current = stat(objects[index], &info) == 0 && S_ISREG(info.st_mode) && state_for(objects[index]) == hashes[index];
        if (current) {
            continue;
        }
        unlink(objects[index]);
        int status = compile_one(sources[index], objects[index]);
        if (status != 0) {
            failed = status;
            break;
        }
        compiled++;
    }
    if (failed != 0) {
        /* No state write: the next invocation must not believe this object is
         * current after a failed or interrupted compile. */
        return failed;
    }
    struct stat output_info;
    int need_link = compiled != 0 || stored_project != project || stat(output, &output_info) != 0;
    for (int index = 0; index < source_count; index++) {
        struct stat info;
        if (stat(objects[index], &info) != 0) {
            need_link = 1;
        }
    }
    if (need_link) {
        int status = link_output(objects);
        if (status != 0) {
            return status;
        }
    } else {
        printf("stoatbuild: up to date (%s)\n", output);
    }
    report_symbols();
    save_state(project, hashes);
    printf("stoatbuild: %s (%d source%s, %d compiled)\n", output, source_count,
           source_count == 1 ? "" : "s", compiled);
    return 0;
}

static void clean_project(void)
{
    unlink(output);
    unlink("build/.stoatbuild.state");
    for (int index = 0; index < source_count; index++) {
        char object[PATH_MAX];
        object_path_for(sources[index], object);
        unlink(object);
    }
    if (rmdir("build/obj") != 0 && errno != ENOENT && errno != ENOTEMPTY) {
        fprintf(stderr, "stoatbuild: rmdir build/obj: %s\n", strerror(errno));
    }
    if (rmdir("build") != 0 && errno != ENOENT && errno != ENOTEMPTY) {
        fprintf(stderr, "stoatbuild: rmdir build: %s\n", strerror(errno));
    }
    printf("stoatbuild: clean\n");
}

static int run_output(void)
{
    char *arguments[2 + 16];
    int count = 0;
    arguments[count++] = output;
    for (int index = 0; index < runarg_count; index++) {
        arguments[count++] = runargs[index];
    }
    arguments[count] = NULL;
    pid_t child = stoat_spawnv(output, arguments, environ, NULL, NULL, 0);
    if (child < 0) {
        perror("stoatbuild: cannot run the output");
        return 127;
    }
    int status = 0;
    while (waitpid(child, &status, 0) < 0) {
        if (errno != EINTR) {
            perror("stoatbuild: wait");
            return 127;
        }
    }
    if (WIFEXITED(status)) {
        printf("stoatbuild: program exited with status %d\n", WEXITSTATUS(status));
        return WEXITSTATUS(status);
    }
    if (WIFSIGNALED(status)) {
        printf("stoatbuild: program ended by signal %d\n", WTERMSIG(status));
        return 128 + WTERMSIG(status);
    }
    return 1;
}

static void usage(const char *program)
{
    printf("usage: %s build|clean|rebuild|run [project-directory]\n", program);
    printf("Reads Stoatfile: output, sources, include, cflags, ldflags, runargs.\n");
}

int main(int argc, char **argv)
{
    const char *command = argc > 1 ? argv[1] : "build";
    const char *directory = argc > 2 ? argv[2] : ".";
    if (argc > 3 || strcmp(command, "--help") == 0 || strcmp(command, "-h") == 0) {
        usage(argv[0]);
        return argc > 3 ? 2 : 0;
    }
    if (chdir(directory) != 0) {
        fprintf(stderr, "stoatbuild: cannot enter %s: %s\n", directory, strerror(errno));
        return 1;
    }
    if (!getcwd(project_root, sizeof project_root)) {
        fail("cannot read the working directory");
        return 1;
    }
    if (parse_project() != 0) {
        return 1;
    }
    if (strcmp(command, "clean") == 0) {
        clean_project();
        return 0;
    }
    if (strcmp(command, "rebuild") == 0) {
        clean_project();
        return build_project();
    }
    if (strcmp(command, "build") == 0) {
        return build_project();
    }
    if (strcmp(command, "run") == 0) {
        int status = build_project();
        if (status != 0) {
            return status;
        }
        return run_output();
    }
    usage(argv[0]);
    return 2;
}
