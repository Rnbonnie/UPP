// Test the DLL loader and guest environment, including an API call from DllMain.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
static int attached;
BOOL WINAPI DllMain(HINSTANCE dll, DWORD reason, LPVOID reserved) {
    (void)dll;
    (void)reserved;
    if (reason == DLL_PROCESS_ATTACH) {
        char buf[6];
        attached = GetEnvironmentVariableA("tEmp", buf, sizeof(buf)) == 8;
    }
    return TRUE;
}
__declspec(dllexport) int guest_check(void) {
    WCHAR buf[16];
    if (!attached || GetEnvironmentVariableW(L"TEMP", buf, 16) != 7) return 21;
    if (buf[0] != L'C' || buf[6] != L'p' || buf[7] != 0) return 22;
    if (GetEnvironmentVariableW(L"HOME", buf, 16) || GetLastError() != ERROR_ENVVAR_NOT_FOUND) return 23;
    return 0;
}
