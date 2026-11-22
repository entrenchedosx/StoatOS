#include "common.h"

static void say_w(const wchar_t *text)
{
    win_say_w(text);
}

void entry(void)
{
    int argc = 0;
    LPWSTR *argv = CommandLineToArgvW(GetCommandLineW(), &argc);
    wchar_t line[256];
    if (!argv) {
        win_say_a("args: CommandLineToArgvW failed\n");
        win_exit(9);
    }
    wchar_t value[128];
    DWORD n = GetEnvironmentVariableW(L"TIGERWIN_TEST", value, 128);
    if (!n) {
        wide_append(value, L"(unset)");
    }
    wchar_t *at = wide_append(line, L"argc=");
    at = wide_append_int(at, argc);
    for (int i = 1; i < argc && i < 4; i++) {
        at = wide_append(at, L" argv");
        at = wide_append_int(at, i);
        at = wide_append(at, L"=");
        at = wide_append(at, argv[i]);
    }
    at = wide_append(at, L" env=");
    at = wide_append(at, value);
    wide_append(at, L"\n");
    say_w(line);
    LocalFree(argv);
    win_exit(7);
}
