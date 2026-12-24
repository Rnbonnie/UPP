/* Win32 window probe. Checks the creation sequence and the message loop, draws with
   StretchDIBits, and exits through WM_CLOSE -> WM_DESTROY -> WM_QUIT.
   With "interactive.txt" next to the EXE it stays open and reports input:
   typed text appears in the title, clicks and keys change the picture. */
#include <windows.h>

#define CHECK(cond, code) do { if (!(cond)) { failure = (code); PostQuitMessage(code); } } while (0)

static int failure, created, nccreated, sizes, timers, interactive;
static int width = 640, height = 400, shade, mouse_x = -1, mouse_y = -1;
static WCHAR typed[64] = L"UPP window probe";
static int typed_len = -1;
static DWORD pixels[640 * 400];

static void say(const char *text) {
    DWORD n = 0;
    while (text[n]) n++;
    WriteFile(GetStdHandle(STD_OUTPUT_HANDLE), text, n, &n, NULL);
}
static void say_num(const char *label, long v) {
    char buf[48];
    int i = 0, j;
    char digits[24];
    while (*label) buf[i++] = *label++;
    if (v < 0) { buf[i++] = '-'; v = -v; }
    j = 0;
    do { digits[j++] = (char)('0' + v % 10); v /= 10; } while (v);
    while (j) buf[i++] = digits[--j];
    buf[i++] = '\n';
    buf[i] = 0;
    say(buf);
}

static void draw(HWND hwnd) {
    for (int y = 0; y < 400; y++)
        for (int x = 0; x < 640; x++) {
            DWORD r = (DWORD)(x * 255 / 639), g = (DWORD)(y * 255 / 399), b = (DWORD)(shade & 255);
            int dx = x - mouse_x, dy = y - mouse_y;
            if (mouse_x >= 0 && dx * dx + dy * dy < 100) r = g = b = 255;
            pixels[y * 640 + x] = (r << 16) | (g << 8) | b;
        }
    BITMAPINFO bmi = {0};
    bmi.bmiHeader.biSize = sizeof bmi.bmiHeader;
    bmi.bmiHeader.biWidth = 640;
    bmi.bmiHeader.biHeight = -400; /* top-down */
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    HDC dc = GetDC(hwnd);
    int lines = StretchDIBits(dc, 0, 0, width, height, 0, 0, 640, 400, pixels, &bmi, DIB_RGB_COLORS, SRCCOPY);
    ReleaseDC(hwnd, dc);
    CHECK(lines == 400, 30);
}

static LRESULT CALLBACK proc(HWND hwnd, UINT msg, WPARAM w, LPARAM l) {
    switch (msg) {
    case WM_NCCREATE: {
        CREATESTRUCTW *cs = (CREATESTRUCTW *)l;
        CHECK(cs->lpCreateParams == (void *)0x1234 && cs->cx > 640 && cs->style == WS_OVERLAPPEDWINDOW, 20);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 77);
        nccreated = 1;
        break;
    }
    case WM_CREATE:
        CHECK(nccreated && GetWindowLongPtrW(hwnd, GWLP_USERDATA) == 77, 21);
        created = 1;
        return 0;
    case WM_SIZE:
        width = LOWORD(l);
        height = HIWORD(l);
        sizes++;
        if (interactive) say_num("WM_SIZE width=", width);
        return 0;
    case WM_APP:
        CHECK(w == 5 && l == 6, 22);
        SetTimer(hwnd, 9, 20, NULL);
        return 0;
    case WM_APP + 1:
        return 99;
    case WM_TIMER:
        CHECK(w == 9, 23);
        if (++timers == 2) {
            KillTimer(hwnd, 9);
            draw(hwnd);
            if (!interactive) PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
        return 0;
    case WM_PAINT: {
        PAINTSTRUCT ps;
        BeginPaint(hwnd, &ps);
        EndPaint(hwnd, &ps);
        draw(hwnd);
        return 0;
    }
    case WM_KEYDOWN:
        say_num("WM_KEYDOWN vk=", (long)w);
        shade += 40;
        draw(hwnd);
        if (w == VK_ESCAPE) PostMessageW(hwnd, WM_CLOSE, 0, 0);
        return 0;
    case WM_CHAR:
        say_num("WM_CHAR code=", (long)w);
        if (typed_len < 0) typed_len = 0;
        if (w == 8 && typed_len > 0) typed_len--;
        else if (w >= 32 && typed_len < 62) typed[typed_len++] = (WCHAR)w;
        typed[typed_len] = 0;
        SetWindowTextW(hwnd, typed);
        return 0;
    case WM_MOUSEMOVE:
        mouse_x = (short)LOWORD(l) * 640 / (width ? width : 1);
        mouse_y = (short)HIWORD(l) * 400 / (height ? height : 1);
        draw(hwnd);
        return 0;
    case WM_LBUTTONDOWN:
    case WM_RBUTTONDOWN:
        say_num(msg == WM_LBUTTONDOWN ? "WM_LBUTTONDOWN x=" : "WM_RBUTTONDOWN x=", (short)LOWORD(l));
        shade += 80;
        draw(hwnd);
        return 0;
    case WM_MOUSEWHEEL:
        say_num("WM_MOUSEWHEEL delta=", (short)HIWORD(w));
        shade += (short)HIWORD(w) / 4;
        draw(hwnd);
        return 0;
    case WM_SETFOCUS:
        if (interactive) say("WM_SETFOCUS\n");
        return 0;
    case WM_DESTROY:
        PostQuitMessage(failure ? failure : 7);
        return 0;
    }
    return DefWindowProcW(hwnd, msg, w, l);
}

int window_entry(void) {
    HINSTANCE inst = GetModuleHandleW(NULL);
    interactive = GetFileAttributesW(L"interactive.txt") != INVALID_FILE_ATTRIBUTES;
    WNDCLASSEXW wc = {sizeof wc};
    wc.style = CS_DBLCLKS;
    wc.lpfnWndProc = proc;
    wc.hInstance = inst;
    wc.lpszClassName = L"UppProbe";
    wc.cbWndExtra = 16;
    if (!RegisterClassExW(&wc)) return 10;
    if (RegisterClassExW(&wc) || GetLastError() != ERROR_CLASS_ALREADY_EXISTS) return 11;

    RECT r = {0, 0, 640, 400};
    AdjustWindowRectEx(&r, WS_OVERLAPPEDWINDOW, FALSE, 0);
    HWND hwnd = CreateWindowExW(0, L"UppProbe", L"UPP window probe", WS_OVERLAPPEDWINDOW,
                                CW_USEDEFAULT, CW_USEDEFAULT, r.right - r.left, r.bottom - r.top,
                                NULL, NULL, inst, (void *)0x1234);
    if (!hwnd || !created || failure) return failure ? failure : 12;
    RECT client;
    GetClientRect(hwnd, &client);
    if (client.right != 640 || client.bottom != 400) return 13;
    if (SetWindowLongPtrW(hwnd, 8, 42) != 0 || GetWindowLongPtrW(hwnd, 8) != 42) return 14;
    if (SendMessageW(hwnd, WM_APP + 1, 0, 0) != 99) return 15;
    ShowWindow(hwnd, SW_SHOW);
    if (!IsWindowVisible(hwnd) || GetFocus() != hwnd) return 16;
    WCHAR title[32];
    if (GetWindowTextW(hwnd, title, 32) != 16 || title[0] != L'U') return 17;
    PostMessageW(hwnd, WM_APP, 5, 6);
    if (interactive) say("interactive: type, click, scroll; Esc or close the window to quit\n");

    MSG msg;
    int rc;
    while ((rc = GetMessageW(&msg, NULL, 0, 0)) > 0) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    if (rc != 0 || msg.message != WM_QUIT) return 18;
    if (IsWindow(hwnd)) return 19;
    if (failure) return failure;
    if (msg.wParam != 7 || timers < 2 || sizes < 1) return 24;
    say("window probe passed\n");
    return 0;
}
