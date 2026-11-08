/* The rest of the C library: string and memory functions, ctype, sorting,
 * the environment, calendar time, setjmp/longjmp, getopt and the clocks. */
#include "check.h"
#include <assert.h>
#include <ctype.h>
#include <fcntl.h>
#include <limits.h>
#include <setjmp.h>
#include <stdint.h>
#include <tiger/tiger.h>
#include <time.h>
#include <unistd.h>

static void memory_functions(void)
{
    char a[64], b[64];
    memset(a, 'x', sizeof a);
    CHECK(a[0] == 'x' && a[63] == 'x');
    for (int i = 0; i < 64; i++) {
        a[i] = (char)i;
    }
    memcpy(b, a, sizeof a);
    CHECK(memcmp(a, b, sizeof a) == 0);
    b[40] = 99;
    CHECK(memcmp(a, b, sizeof a) < 0 && memcmp(b, a, sizeof a) > 0);
    CHECK(memcmp(a, b, 40) == 0);
    /* Overlapping moves in both directions. */
    memmove(a + 8, a, 40);
    for (int i = 0; i < 40; i++) {
        CHECK(a[8 + i] == (char)i);
    }
    for (int i = 0; i < 64; i++) {
        a[i] = (char)i;
    }
    memmove(a, a + 8, 40);
    for (int i = 0; i < 40; i++) {
        CHECK(a[i] == (char)(i + 8));
    }
    CHECK(memchr(a, 20, 64) == a + 12);
    CHECK(memchr(a, 200, 64) == NULL);
    const char *repeated = "abcabc";
    CHECK(memrchr(repeated, 'b', 6) == repeated + 4 && memrchr(repeated, 'z', 6) == NULL);
}

static void string_functions(void)
{
    CHECK(strlen("") == 0 && strlen("twelve chars") == 12);
    CHECK(strnlen("abcdef", 3) == 3 && strnlen("ab", 10) == 2);
    CHECK(strcmp("abc", "abc") == 0 && strcmp("abc", "abd") < 0 && strcmp("b", "a") > 0 && strcmp("a", "ab") < 0);
    CHECK(strncmp("abcdef", "abcxyz", 3) == 0 && strncmp("abcdef", "abcxyz", 4) < 0);
    CHECK(strcasecmp("HeLLo", "hello") == 0 && strncasecmp("HELLO", "help", 3) == 0 && strcasecmp("a", "B") < 0);
    char buffer[64];
    strcpy(buffer, "foo");
    strcat(buffer, "bar");
    CHECK(strcmp(buffer, "foobar") == 0);
    strncat(buffer, "bazqux", 3);
    CHECK(strcmp(buffer, "foobarbaz") == 0);
    strncpy(buffer, "hi", 5);
    CHECK(memcmp(buffer, "hi\0\0\0", 5) == 0 && buffer[5] == 'r');
    CHECK(strlcpy(buffer, "truncated", 4) == 9 && strcmp(buffer, "tru") == 0);
    CHECK(strlcat(buffer, "ncated", sizeof buffer) == 9 && strcmp(buffer, "truncated") == 0);
    const char *h = "hello world";
    CHECK(strchr(h, 'o') == h + 4 && strrchr(h, 'o') == h + 7 && strchr(h, 'z') == NULL && strchr(h, 0) == h + 11);
    CHECK(strstr(h, "world") == h + 6 && strstr(h, "") == h && strstr(h, "xyz") == NULL && strstr(h, "lo w") == h + 3);
    CHECK(strspn("aabbcc", "ab") == 4 && strcspn("hello, world", ", ") == 5);
    const char *greeting = "hello";
    CHECK(strpbrk(greeting, "xyl") == greeting + 2 && strpbrk(greeting, "xyz") == NULL);
    char text[] = "alpha, beta;gamma  delta";
    char *save = NULL;
    char *token = strtok_r(text, ", ;", &save);
    const char *expected[] = {"alpha", "beta", "gamma", "delta"};
    int n = 0;
    for (; token; token = strtok_r(NULL, ", ;", &save)) {
        CHECK(n < 4 && strcmp(token, expected[n]) == 0);
        n++;
    }
    CHECK(n == 4);
    char again[] = "a:b";
    CHECK(strcmp(strtok(again, ":"), "a") == 0 && strcmp(strtok(NULL, ":"), "b") == 0 && strtok(NULL, ":") == NULL);
    CHECK(strcmp(strerror(ENOENT), "No such file or directory") == 0 && strcmp(strerror(0), "Success") == 0);
    CHECK(strstr(strerror(9999), "Unknown error") != NULL);
}

static void ctype_functions(void)
{
    for (int c = 0; c < 128; c++) {
        CHECK((isalpha(c) != 0) == ((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z')));
        CHECK((isdigit(c) != 0) == (c >= '0' && c <= '9'));
        CHECK((isspace(c) != 0) == (c == ' ' || (c >= 9 && c <= 13)));
        CHECK((isprint(c) != 0) == (c >= 32 && c < 127));
        CHECK((ispunct(c) != 0) == (isprint(c) && !isalnum(c) && c != ' '));
    }
    CHECK(toupper('a') == 'A' && toupper('Z') == 'Z' && tolower('Q') == 'q' && tolower('1') == '1');
    CHECK(isxdigit('f') && isxdigit('A') && !isxdigit('g'));
}

static int compare_int(const void *a, const void *b)
{
    int x = *(const int *)a, y = *(const int *)b;
    return (x > y) - (x < y);
}

static int compare_string(const void *a, const void *b)
{
    return strcmp(*(char *const *)a, *(char *const *)b);
}

static void sorting_and_searching(void)
{
    static int numbers[3000];
    srand(12345);
    for (int i = 0; i < 3000; i++) {
        numbers[i] = rand() % 1000;
    }
    qsort(numbers, 3000, sizeof numbers[0], compare_int);
    for (int i = 1; i < 3000; i++) {
        CHECK(numbers[i - 1] <= numbers[i]);
    }
    int key = numbers[1234];
    int *found = bsearch(&key, numbers, 3000, sizeof numbers[0], compare_int);
    CHECK(found != NULL && *found == key);
    key = -5;
    CHECK(bsearch(&key, numbers, 3000, sizeof numbers[0], compare_int) == NULL);
    char *words[] = {"pear", "apple", "fig", "banana", "cherry"};
    qsort(words, 5, sizeof words[0], compare_string);
    CHECK(strcmp(words[0], "apple") == 0 && strcmp(words[4], "pear") == 0);
    qsort(numbers, 1, sizeof numbers[0], compare_int);
    qsort(numbers, 0, sizeof numbers[0], compare_int);

    srand(1);
    int first = rand();
    srand(1);
    CHECK(rand() == first);
    CHECK(abs(-5) == 5 && labs(-5L) == 5 && llabs(-5LL) == 5);
    div_t d = div(-7, 2);
    CHECK(d.quot == -3 && d.rem == -1);
}

static void environment(void)
{
    CHECK(getenv("TIGER_NO_SUCH_VARIABLE") == NULL);
    CHECK(setenv("TIGER_X", "one", 1) == 0);
    CHECK(strcmp(getenv("TIGER_X"), "one") == 0);
    CHECK(setenv("TIGER_X", "two", 0) == 0 && strcmp(getenv("TIGER_X"), "one") == 0);
    CHECK(setenv("TIGER_X", "two", 1) == 0 && strcmp(getenv("TIGER_X"), "two") == 0);
    CHECK(setenv("TIGER_Y", "yy", 1) == 0 && strcmp(getenv("TIGER_Y"), "yy") == 0);
    CHECK(unsetenv("TIGER_X") == 0 && getenv("TIGER_X") == NULL && strcmp(getenv("TIGER_Y"), "yy") == 0);
    CHECK(setenv("", "v", 1) == -1 && errno == EINVAL);
    CHECK(setenv("A=B", "v", 1) == -1 && errno == EINVAL);
    static char entry[] = "TIGER_Z=zz";
    CHECK(putenv(entry) == 0 && strcmp(getenv("TIGER_Z"), "zz") == 0);
}

static void calendar(void)
{
    time_t epoch = 0;
    struct tm *t = gmtime(&epoch);
    CHECK(t->tm_year == 70 && t->tm_mon == 0 && t->tm_mday == 1 && t->tm_hour == 0 && t->tm_wday == 4 && t->tm_yday == 0);
    time_t stamp = 1700000000; /* 2023-11-14 22:13:20 UTC, a Tuesday */
    struct tm broken;
    gmtime_r(&stamp, &broken);
    CHECK(broken.tm_year == 123 && broken.tm_mon == 10 && broken.tm_mday == 14);
    CHECK(broken.tm_hour == 22 && broken.tm_min == 13 && broken.tm_sec == 20 && broken.tm_wday == 2 && broken.tm_yday == 317);
    char text[64];
    CHECK(strftime(text, sizeof text, "%Y-%m-%d %H:%M:%S %j %a %b %p", &broken) > 0);
    CHECK(strcmp(text, "2023-11-14 22:13:20 318 Tue Nov PM") == 0);
    CHECK(strftime(text, sizeof text, "%F %T|%e|%y|%%", &broken) > 0 && strcmp(text, "2023-11-14 22:13:20|14|23|%") == 0);
    CHECK(strftime(text, 5, "%Y-%m-%d", &broken) == 0); /* does not fit */
    CHECK(timegm(&broken) == stamp);
    CHECK(mktime(&broken) == stamp);
    struct tm normalise = {.tm_year = 100, .tm_mon = 12, .tm_mday = 32}; /* month 13, day 32 */
    time_t fixed = timegm(&normalise);
    CHECK(normalise.tm_year == 101 && normalise.tm_mon == 1 && normalise.tm_mday == 1 && fixed == 980985600);
    time_t leap = 951782400; /* 2000-02-29 */
    gmtime_r(&leap, &broken);
    CHECK(broken.tm_mon == 1 && broken.tm_mday == 29 && broken.tm_yday == 59);
    time_t before = -86400; /* 1969-12-31 */
    gmtime_r(&before, &broken);
    CHECK(broken.tm_year == 69 && broken.tm_mon == 11 && broken.tm_mday == 31 && broken.tm_wday == 3);
    CHECK(strcmp(ctime(&stamp), "Tue Nov 14 22:13:20 2023\n") == 0);
}

static void clocks(void)
{
    struct timespec a, b;
    CHECK(clock_gettime(CLOCK_MONOTONIC, &a) == 0);
    usleep(30000);
    CHECK(clock_gettime(CLOCK_MONOTONIC, &b) == 0);
    long long elapsed = (b.tv_sec - a.tv_sec) * 1000000000LL + (b.tv_nsec - a.tv_nsec);
    CHECK(elapsed >= 20000000LL); /* at least most of 30 ms passed */
    CHECK(a.tv_nsec >= 0 && a.tv_nsec < 1000000000L);
    time_t now = time(NULL);
    CHECK(now > 1700000000); /* the RTC read at boot is a real date */
    struct timespec r1, r2;
    CHECK(clock_gettime(CLOCK_REALTIME, &r1) == 0 && clock_gettime(CLOCK_REALTIME, &r2) == 0);
    CHECK(r2.tv_sec >= r1.tv_sec && r1.tv_sec >= now - 1);
    CHECK_FAILS(clock_gettime(77, &a), EINVAL);
    clock_t c1 = clock();
    usleep(5000);
    CHECK(clock() >= c1);
    uint64_t u1 = tiger_monotonic_us();
    usleep(2000);
    CHECK(tiger_monotonic_us() > u1);
}

static jmp_buf environment_buffer;
static volatile int depth_reached;

static void deep(int depth)
{
    depth_reached = depth;
    if (depth == 5) {
        longjmp(environment_buffer, depth * 10);
    }
    deep(depth + 1);
}

static void setjmp_longjmp(void)
{
    int value = setjmp(environment_buffer);
    if (value == 0) {
        deep(0);
        CHECK(0 && "unreachable");
    }
    CHECK(value == 50 && depth_reached == 5);
    int zero = setjmp(environment_buffer);
    if (zero == 0) {
        longjmp(environment_buffer, 0); /* a zero value becomes 1 */
    }
    CHECK(zero == 1);
}

static void options(void)
{
    char *argv[] = {"prog", "-a", "-b", "value", "-cfoo", "file1", "file2", NULL};
    int argc = 7, seen_a = 0;
    char *b = NULL, *c = NULL;
    optind = 1;
    opterr = 0;
    for (int o; (o = getopt(argc, argv, "ab:c:")) != -1;) {
        if (o == 'a') {
            seen_a = 1;
        } else if (o == 'b') {
            b = optarg;
        } else if (o == 'c') {
            c = optarg;
        } else {
            CHECK(0 && "unexpected option");
        }
    }
    CHECK(seen_a && b && strcmp(b, "value") == 0 && c && strcmp(c, "foo") == 0);
    CHECK(optind == 5 && strcmp(argv[optind], "file1") == 0);
    char *bad[] = {"prog", "-z", NULL};
    optind = 1;
    CHECK(getopt(2, bad, "a") == '?' && optopt == 'z');
}

static void thread_local_errno(void)
{
    errno = 0;
    CHECK_FAILS(open("/nonexistent/file", 0), ENOENT);
    int *address = &errno; /* taking the address needs fs:0 to hold the thread pointer */
    CHECK(*address == ENOENT);
    errno = 0;
    CHECK(*address == 0);
}

int main(void)
{
    assert(1 + 1 == 2);
    memory_functions();
    string_functions();
    ctype_functions();
    sorting_and_searching();
    environment();
    calendar();
    clocks();
    setjmp_longjmp();
    options();
    thread_local_errno();
    PASS("misc");
}
