#include "common.h"

void entry(void)
{
    DWORD error = 0;
    char buffer[16];
    DWORD got = 0;

    SetLastError(0);
    if (CloseHandle((HANDLE)(ULONG_PTR)0x1234) != 0 || GetLastError() != ERROR_INVALID_HANDLE) {
        win_say_a("invalid: CloseHandle accepted a bogus handle\n");
        win_exit(20);
    }
    SetLastError(0);
    if (ReadFile((HANDLE)(ULONG_PTR)0x1234, buffer, sizeof buffer, &got, 0) != 0 ||
        GetLastError() != ERROR_INVALID_HANDLE) {
        win_say_a("invalid: ReadFile accepted a bogus handle\n");
        win_exit(21);
    }
    SetLastError(0);
    if (GetFileSize((HANDLE)(ULONG_PTR)0x1234, NULL) != INVALID_FILE_SIZE ||
        GetLastError() != ERROR_INVALID_HANDLE) {
        win_say_a("invalid: GetFileSize accepted a bogus handle\n");
        win_exit(22);
    }
    SetLastError(0);
    if (GetProcAddress((HMODULE)(ULONG_PTR)0x1234, "Nope") != NULL ||
        GetLastError() != ERROR_MOD_NOT_FOUND) {
        win_say_a("invalid: GetProcAddress accepted a bogus module\n");
        win_exit(23);
    }
    if (FreeLibrary((HMODULE)(ULONG_PTR)0x1234) != 0) {
        win_say_a("invalid: FreeLibrary accepted a bogus module\n");
        win_exit(24);
    }
    if (GetModuleHandleW(L"absent.dll") != NULL) {
        win_say_a("invalid: GetModuleHandleW invented a module\n");
        win_exit(25);
    }
    win_say_a("invalid: invalid handles and modules rejected\n");
    win_exit(0);
}
