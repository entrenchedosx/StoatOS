#include "common.h"

void entry(void)
{
    const wchar_t *path = L"C:\\tmp\\tigerwin-file.txt";
    const char *payload = "TigerWin file payload\n";
    HANDLE file = CreateFileW(path, GENERIC_READ | GENERIC_WRITE, 0, 0, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, 0);
    if (file == INVALID_HANDLE_VALUE) {
        win_say_a("file: CreateFileW failed\n");
        win_exit(10);
    }
    DWORD written = 0;
    if (!WriteFile(file, payload, (DWORD)lstrlenA(payload), &written, 0) || written != (DWORD)lstrlenA(payload)) {
        win_say_a("file: WriteFile failed\n");
        CloseHandle(file);
        win_exit(11);
    }
    if (SetFilePointer(file, 0, 0, 0) != 0) {
        win_say_a("file: SetFilePointer failed\n");
        CloseHandle(file);
        win_exit(12);
    }
    char readback[64];
    DWORD got = 0;
    if (!ReadFile(file, readback, sizeof readback - 1, &got, 0) || got == 0) {
        win_say_a("file: ReadFile failed\n");
        CloseHandle(file);
        win_exit(13);
    }
    readback[got] = 0;
    CloseHandle(file);
    if (lstrlenA(readback) != lstrlenA(payload)) {
        win_say_a("file: content mismatch\n");
        win_exit(14);
    }
    char *heap = HeapAlloc(GetProcessHeap(), HEAP_ZERO_MEMORY, 64);
    if (!heap) {
        win_say_a("file: HeapAlloc failed\n");
        win_exit(15);
    }
    heap[0] = 'H';
    heap[1] = 0;
    void *virtual_memory = VirtualAlloc(0, 4096, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
    if (!virtual_memory) {
        win_say_a("file: VirtualAlloc failed\n");
        win_exit(16);
    }
    ((char *)virtual_memory)[0] = 'V';
    if (!VirtualFree(virtual_memory, 0, MEM_RELEASE)) {
        win_say_a("file: VirtualFree failed\n");
        win_exit(17);
    }
    HeapFree(GetProcessHeap(), 0, heap);
    win_say_a("file: read/write/heap/virtual ok\n");
    win_exit(0);
}
