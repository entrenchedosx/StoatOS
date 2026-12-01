/*
 * A genuine Windows x64 GUI fixture for StoatWin.
 *
 * It is compiled by MinGW-w64 with the native Windows headers and libraries,
 * linked with the Windows GUI subsystem, and left as an unchanged PE32+ image.
 * There is no StoatOS dependency in this source: the entry point uses USER32
 * and GDI32 exactly as a small Win32 application would.
 */
#include <windows.h>

static unsigned clicks;
static unsigned keys;

static int wide_length(const wchar_t *text)
{
    int n = 0;
    while (text[n]) {
        n++;
    }
    return n;
}

static void append_unsigned(wchar_t *out, int *at, unsigned value)
{
    wchar_t digits[16];
    int count = 0;
    if (value == 0) {
        out[(*at)++] = L'0';
        return;
    }
    while (value && count < (int)(sizeof digits / sizeof digits[0])) {
        digits[count++] = (wchar_t)(L'0' + value % 10);
        value /= 10;
    }
    while (count > 0) {
        out[(*at)++] = digits[--count];
    }
}

static void label_unsigned(HDC dc, int x, int y, const wchar_t *label, unsigned value)
{
    wchar_t text[64];
    int at = 0;
    while (*label && at < (int)(sizeof text / sizeof text[0]) - 8) {
        text[at++] = *label++;
    }
    append_unsigned(text, &at, value);
    TextOutW(dc, x, y, text, at);
}

static LRESULT CALLBACK window_proc(HWND hwnd, UINT message, WPARAM wparam, LPARAM lparam)
{
    switch (message) {
        case WM_PAINT: {
            PAINTSTRUCT paint;
            HDC dc = BeginPaint(hwnd, &paint);
            RECT client;
            GetClientRect(hwnd, &client);

            HBRUSH background = CreateSolidBrush(RGB(18, 24, 32));
            FillRect(dc, &client, background);
            DeleteObject(background);

            SetTextColor(dc, RGB(245, 185, 80));
            TextOutW(dc, 24, 32, L"WINDOWS GUI ON STOATOS", 22);

            SetTextColor(dc, RGB(232, 238, 245));
            TextOutW(dc, 24, 82, L"REAL PE32+ USER32/GDI32", 23);

            HBRUSH accent = CreateSolidBrush(RGB(48, 112, 160));
            HGDIOBJ previous = SelectObject(dc, accent);
            Rectangle(dc, 24, 132, 224, 176);
            SelectObject(dc, previous);
            DeleteObject(accent);

            SetTextColor(dc, RGB(232, 238, 245));
            label_unsigned(dc, 40, 144, L"CLICKS ", clicks);
            label_unsigned(dc, 250, 144, L"KEYS ", keys);
            TextOutW(dc, 24, 220, L"CLICK OR PRESS SPACE", 20);

            EndPaint(hwnd, &paint);
            return 0;
        }
        case WM_LBUTTONDOWN:
            clicks++;
            InvalidateRect(hwnd, NULL, TRUE);
            return 0;
        case WM_KEYDOWN:
            if (wparam == VK_SPACE) {
                keys++;
                InvalidateRect(hwnd, NULL, TRUE);
            }
            return 0;
        case WM_CLOSE:
            DestroyWindow(hwnd);
            return 0;
        case WM_DESTROY:
            PostQuitMessage(0);
            return 0;
        default:
            return DefWindowProcW(hwnd, message, wparam, lparam);
    }
}

void entry(void)
{
    HINSTANCE instance = GetModuleHandleW(NULL);
    WNDCLASSEXW cls;
    cls.cbSize = sizeof cls;
    cls.style = CS_HREDRAW | CS_VREDRAW;
    cls.lpfnWndProc = window_proc;
    cls.cbClsExtra = 0;
    cls.cbWndExtra = 0;
    cls.hInstance = instance;
    cls.hIcon = NULL;
    cls.hCursor = NULL;
    cls.hbrBackground = NULL;
    cls.lpszMenuName = NULL;
    cls.lpszClassName = L"StoatWinGui";
    cls.hIconSm = NULL;

    if (!RegisterClassExW(&cls)) {
        ExitProcess(2);
    }
    HWND hwnd = CreateWindowExW(0, L"StoatWinGui", L"StoatWin GUI", WS_OVERLAPPEDWINDOW,
                                80, 80, 480, 320, NULL, NULL, instance, NULL);
    if (!hwnd) {
        ExitProcess(3);
    }
    ShowWindow(hwnd, SW_SHOW);
    UpdateWindow(hwnd);

    MSG message;
    while (GetMessageW(&message, NULL, 0, 0) > 0) {
        TranslateMessage(&message);
        DispatchMessageW(&message);
    }
    ExitProcess(0);
}
