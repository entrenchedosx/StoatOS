/* <time.h> and <sys/time.h>. There is one clock (the RTC read at boot plus the
 * monotonic uptime) and no time zones: local time is UTC. */
#include "internal.h"
#include <string.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

int clock_gettime(clockid_t clock, struct timespec *result)
{
    return (int)__tiger_result(tiger_syscall(TIGER_SYS_CLOCK_GETTIME, clock, (long)result, 0, 0));
}

int clock_getres(clockid_t clock, struct timespec *result)
{
    if (clock != CLOCK_REALTIME && clock != CLOCK_MONOTONIC) {
        errno = EINVAL;
        return -1;
    }
    if (result) {
        /* CLOCK_GETTIME reports nanoseconds. */
        result->tv_sec = 0;
        result->tv_nsec = 1;
    }
    return 0;
}

/* TigerOS uses UTC; there is no timezone database yet. */
void tzset(void)
{
}

time_t time(time_t *result)
{
    struct timespec now;
    time_t seconds = clock_gettime(CLOCK_REALTIME, &now) < 0 ? (time_t)-1 : now.tv_sec;
    if (result) {
        *result = seconds;
    }
    return seconds;
}

int gettimeofday(struct timeval *restrict result, void *restrict timezone)
{
    (void)timezone;
    struct timespec now;
    if (clock_gettime(CLOCK_REALTIME, &now) < 0) {
        return -1;
    }
    result->tv_sec = now.tv_sec;
    result->tv_usec = now.tv_nsec / 1000;
    return 0;
}

/* Elapsed time since the first call stands in for CPU time: the kernel does
 * not account CPU time per process. */
clock_t clock(void)
{
    static long long start = -1;
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    long long us = (long long)now.tv_sec * 1000000 + now.tv_nsec / 1000;
    long long unset = -1;
    __atomic_compare_exchange_n(&start, &unset, us, 0, __ATOMIC_RELAXED, __ATOMIC_RELAXED); /* the first caller sets it */
    return (clock_t)(us - __atomic_load_n(&start, __ATOMIC_RELAXED));
}

double difftime(time_t end, time_t start)
{
    return (double)(end - start);
}

int nanosleep(const struct timespec *request, struct timespec *remaining)
{
    if (request->tv_sec < 0 || request->tv_nsec < 0 || request->tv_nsec >= 1000000000L) {
        errno = EINVAL;
        return -1;
    }
    long long ms = (long long)request->tv_sec * 1000 + (request->tv_nsec + 999999) / 1000000;
    while (ms > 0) {
        long step = ms > 3600000 ? 3600000 : (long)ms;
        tiger_syscall(TIGER_SYS_SLEEP_3, step, 0, 0, 0);
        ms -= step;
    }
    if (remaining) {
        remaining->tv_sec = remaining->tv_nsec = 0;
    }
    return 0;
}

/* Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm). */
static void civil_from_days(long long days, int *year, int *month, int *day)
{
    days += 719468;
    long long era = (days >= 0 ? days : days - 146096) / 146097;
    unsigned long doe = (unsigned long)(days - era * 146097);
    unsigned long yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    long long y = (long long)yoe + era * 400;
    unsigned long doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    unsigned long mp = (5 * doy + 2) / 153;
    *day = (int)(doy - (153 * mp + 2) / 5 + 1);
    *month = (int)(mp < 10 ? mp + 3 : mp - 9);
    *year = (int)(y + (*month <= 2));
}

static long long days_from_civil(long long year, int month, int day)
{
    year -= month <= 2;
    long long era = (year >= 0 ? year : year - 399) / 400;
    unsigned long yoe = (unsigned long)(year - era * 400);
    unsigned long doy = (153 * (month > 2 ? month - 3 : month + 9) + 2) / 5 + day - 1;
    unsigned long doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    return era * 146097 + (long long)doe - 719468;
}

struct tm *gmtime_r(const time_t *time, struct tm *result)
{
    long long t = *time;
    long long days = t / 86400;
    long long rest = t % 86400;
    if (rest < 0) {
        rest += 86400;
        days--;
    }
    int year, month, day;
    civil_from_days(days, &year, &month, &day);
    result->tm_sec = (int)(rest % 60);
    result->tm_min = (int)(rest / 60 % 60);
    result->tm_hour = (int)(rest / 3600);
    result->tm_mday = day;
    result->tm_mon = month - 1;
    result->tm_year = year - 1900;
    long long weekday = (days + 4) % 7;
    result->tm_wday = (int)(weekday < 0 ? weekday + 7 : weekday);
    result->tm_yday = (int)(days - days_from_civil(year, 1, 1));
    result->tm_isdst = 0;
    result->tm_gmtoff = 0;
    result->tm_zone = "UTC";
    return result;
}

struct tm *gmtime(const time_t *time)
{
    static __thread struct tm buffer; /* one result buffer per thread */
    return gmtime_r(time, &buffer);
}

struct tm *localtime_r(const time_t *time, struct tm *result)
{
    return gmtime_r(time, result);
}

struct tm *localtime(const time_t *time)
{
    return gmtime(time);
}

time_t timegm(struct tm *tm)
{
    long long month = tm->tm_mon;
    long long year = tm->tm_year + 1900LL + month / 12;
    month %= 12;
    if (month < 0) {
        month += 12;
        year--;
    }
    long long days = days_from_civil(year, (int)month + 1, 1) + (tm->tm_mday - 1);
    time_t t = days * 86400 + tm->tm_hour * 3600L + tm->tm_min * 60L + tm->tm_sec;
    gmtime_r(&t, tm); /* normalise the fields */
    return t;
}

time_t mktime(struct tm *tm)
{
    return timegm(tm);
}

static const char *const day_names[] = {"Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"};
static const char *const month_names[] = {"January", "February", "March",     "April",   "May",      "June",
                                          "July",    "August",   "September", "October", "November", "December"};

static size_t put_text(char *out, const char *text, size_t limit)
{
    size_t n = strlen(text);
    if (limit && n > limit) {
        n = limit;
    }
    memcpy(out, text, n);
    return n;
}

static size_t put_number(char *out, size_t room, long value, int width, char pad)
{
    char digits[24];
    int n = 0;
    unsigned long v = value < 0 ? (unsigned long)-value : (unsigned long)value;
    do {
        digits[n++] = (char)('0' + v % 10);
        v /= 10;
    } while (v);
    size_t length = 0;
    int total = n < width ? width : n;
    for (int i = 0; i < total && length < room; i++) {
        int from_end = total - 1 - i;
        out[length++] = from_end < n ? digits[from_end] : pad;
    }
    return length;
}

size_t strftime(char *buffer, size_t size, const char *format, const struct tm *tm)
{
    size_t length = 0;
    if (size == 0) {
        return 0;
    }
    for (const char *p = format; *p; p++) {
        char piece[64];
        size_t n = 0;
        if (*p != '%') {
            piece[0] = *p;
            n = 1;
        } else {
            switch (*++p) {
            case 'Y': n = put_number(piece, 32, tm->tm_year + 1900, 4, '0'); break;
            case 'y': n = put_number(piece, 32, (tm->tm_year + 1900) % 100, 2, '0'); break;
            case 'm': n = put_number(piece, 32, tm->tm_mon + 1, 2, '0'); break;
            case 'd': n = put_number(piece, 32, tm->tm_mday, 2, '0'); break;
            case 'e': n = put_number(piece, 32, tm->tm_mday, 2, ' '); break;
            case 'H': n = put_number(piece, 32, tm->tm_hour, 2, '0'); break;
            case 'I': n = put_number(piece, 32, tm->tm_hour % 12 ? tm->tm_hour % 12 : 12, 2, '0'); break;
            case 'M': n = put_number(piece, 32, tm->tm_min, 2, '0'); break;
            case 'S': n = put_number(piece, 32, tm->tm_sec, 2, '0'); break;
            case 'j': n = put_number(piece, 32, tm->tm_yday + 1, 3, '0'); break;
            case 'p': n = put_text(piece, tm->tm_hour < 12 ? "AM" : "PM", 0); break;
            case 'a': n = put_text(piece, day_names[tm->tm_wday % 7], 3); break;
            case 'A': n = put_text(piece, day_names[tm->tm_wday % 7], 0); break;
            case 'b':
            case 'h': n = put_text(piece, month_names[tm->tm_mon % 12], 3); break;
            case 'B': n = put_text(piece, month_names[tm->tm_mon % 12], 0); break;
            case 'Z': n = put_text(piece, "UTC", 0); break;
            case 'z': n = put_text(piece, "+0000", 0); break;
            case 'F':
                n = strftime(piece, sizeof piece, "%Y-%m-%d", tm);
                break;
            case 'T':
                n = strftime(piece, sizeof piece, "%H:%M:%S", tm);
                break;
            case 'D':
                n = strftime(piece, sizeof piece, "%m/%d/%y", tm);
                break;
            case 'R':
                n = strftime(piece, sizeof piece, "%H:%M", tm);
                break;
            case 'n': piece[0] = '\n'; n = 1; break;
            case 't': piece[0] = '\t'; n = 1; break;
            case '%': piece[0] = '%'; n = 1; break;
            default:
                piece[0] = '%';
                piece[1] = *p;
                n = *p ? 2 : 1;
                if (!*p) {
                    p--;
                }
                break;
            }
        }
        if (length + n >= size) {
            return 0;
        }
        memcpy(buffer + length, piece, n);
        length += n;
    }
    buffer[length] = 0;
    return length;
}

char *asctime_r(const struct tm *tm, char *buffer)
{
    strftime(buffer, 26, "%a %b %e %H:%M:%S %Y\n", tm);
    return buffer;
}

char *asctime(const struct tm *tm)
{
    static __thread char buffer[32]; /* one result buffer per thread */
    return asctime_r(tm, buffer);
}

char *ctime_r(const time_t *time, char *buffer)
{
    struct tm broken;
    return asctime_r(gmtime_r(time, &broken), buffer);
}

char *ctime(const time_t *time)
{
    struct tm broken;
    return asctime(gmtime_r(time, &broken));
}
