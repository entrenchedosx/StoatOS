#include "common.h"

void entry(void)
{
    HKEY key = NULL;
    DWORD disposition = 0;
    int opened = 0;
    LONG status = RegOpenKeyExW(HKEY_CURRENT_USER, L"Software\\StoatWin", 0,
                                KEY_ALL_ACCESS, &key);
    if (status == 0 && key) {
        opened = 1;
    } else {
        status = RegCreateKeyExW(HKEY_CURRENT_USER, L"Software\\StoatWin", 0, NULL, 0,
                                 KEY_ALL_ACCESS, NULL, &key, &disposition);
    }
    if (status != 0 || !key) {
        win_say_a("registry: open/create failed\n");
        win_exit(40);
    }

    wchar_t value[32];
    DWORD value_size = sizeof value;
    DWORD value_type = 0;
    status = RegQueryValueExW(key, L"State", NULL, &value_type, (BYTE *)value, &value_size);
    if (status == 0) {
        if (value_type != REG_SZ || value_size < 6 * sizeof(wchar_t) ||
            value[0] != L'h' || value[1] != L'e' || value[2] != L'l' ||
            value[3] != L'l' || value[4] != L'o' || value[5] != 0) {
            RegCloseKey(key);
            win_say_a("registry: stored value mismatch\n");
            win_exit(41);
        }
        RegCloseKey(key);
        win_say_a(opened ? "registry: read hello via open\n" : "registry: read hello\n");
        win_exit(0);
    }

    const wchar_t payload[] = L"hello";
    status = RegSetValueExW(key, L"State", 0, REG_SZ, (const BYTE *)payload, sizeof payload);
    RegCloseKey(key);
    if (status != 0) {
        win_say_a("registry: write failed\n");
        win_exit(42);
    }
    win_say_a("registry: wrote hello\n");
    win_exit(0);
}
