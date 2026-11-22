#include <windows.h>

static int initialised;

__declspec(dllexport) int helper_add(int a, int b)
{
    return a + b + (initialised ? 0 : 1000);
}

__declspec(dllexport) const char *helper_name(void)
{
    return "TigerWin helper.dll";
}

BOOL WINAPI DllMain(HINSTANCE instance, DWORD reason, LPVOID reserved)
{
    (void)instance;
    (void)reserved;
    if (reason == DLL_PROCESS_ATTACH) {
        initialised = 1;
    }
    return TRUE;
}
