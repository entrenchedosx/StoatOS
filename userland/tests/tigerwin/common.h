#ifndef TIGERWIN_FIXTURE_COMMON_H
#define TIGERWIN_FIXTURE_COMMON_H

#include <windows.h>

static void win_say_a(const char *text)
{
    DWORD written = 0;
    WriteFile(GetStdHandle(STD_OUTPUT_HANDLE), text, (DWORD)lstrlenA(text), &written, 0);
}

static void win_say_w(const wchar_t *text)
{
    DWORD written = 0;
    WriteConsoleW(GetStdHandle(STD_OUTPUT_HANDLE), text, (DWORD)lstrlenW(text), &written, 0);
}

static void win_exit(UINT code)
{
    ExitProcess(code);
}

static wchar_t *wide_append(wchar_t *at, const wchar_t *text)
{
    while (*text) {
        *at++ = *text++;
    }
    *at = 0;
    return at;
}

static wchar_t *wide_append_int(wchar_t *at, int value)
{
    wchar_t digits[16];
    int n = 0;
    unsigned int v = value < 0 ? (unsigned int)(-value) : (unsigned int)value;
    if (value < 0) {
        *at++ = '-';
    }
    do {
        digits[n++] = (wchar_t)('0' + v % 10);
        v /= 10;
    } while (v);
    while (n) {
        *at++ = digits[--n];
    }
    *at = 0;
    return at;
}

static char *ascii_append(char *at, const char *text)
{
    while (*text) {
        *at++ = *text++;
    }
    *at = 0;
    return at;
}

static char *ascii_append_int(char *at, int value)
{
    char digits[16];
    int n = 0;
    unsigned int v = value < 0 ? (unsigned int)(-value) : (unsigned int)value;
    if (value < 0) {
        *at++ = '-';
    }
    do {
        digits[n++] = (char)('0' + v % 10);
        v /= 10;
    } while (v);
    while (n) {
        *at++ = digits[--n];
    }
    *at = 0;
    return at;
}

#endif
