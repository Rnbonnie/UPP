// Test the DLL loader and guest environment, including an API call from DllMain.
#define WIN32_LEAN_AND_MEAN
#define _WIN32_WINNT 0x0A00
#include <windows.h>
#include <appmodel.h>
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
    FILETIME creation, exit_time, kernel, user;
    if (!GetProcessTimes(GetCurrentProcess(), &creation, &exit_time, &kernel, &user)) return 24;
    if (!creation.dwHighDateTime) return 25;
    if (GetProcessTimes(NULL, &creation, &exit_time, &kernel, &user)) return 26;
    if (GetLastError()!=ERROR_INVALID_HANDLE) return 27;
    UINT32 len = 0;
    LONG result = GetCurrentPackageFullName(&len, NULL);
    if (result == APPMODEL_ERROR_NO_PACKAGE) return 0;
    if (result != ERROR_INSUFFICIENT_BUFFER || len > 128 || len < 2) return 28;
    WCHAR name[128];
    if (GetCurrentPackageFullName(&len, name) || name[len-1] != 0) return 29;
    if (name[0] != L'U' || name[1] != L'P') return 30;
    len = 128;
    if (GetCurrentPackageFamilyName(&len, name) || name[len-1] != 0) return 31;
    OutputDebugStringW(name);
    return 0;
}
