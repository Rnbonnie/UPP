// A native ABI test. No Windows CRT, XAML or UI thread.
#define WIN32_LEAN_AND_MEAN
#define WINVER 0x0A00
#define _WIN32_WINNT 0x0A00
#define WINAPI_FAMILY WINAPI_FAMILY_APP
#define COBJMACROS
#define WIDL_using_Windows_ApplicationModel_Core
#define INITGUID
#include <windows.h>
#include <roapi.h>
#include <winstring.h>
#include <windows.applicationmodel.core.h>

#ifdef GUEST_DLL
__declspec(dllimport) int guest_check(void);
#endif
int probe_entry(void) {
#ifdef GUEST_DLL
    int check = guest_check();
    if (check) return check;
#endif
    const WCHAR class_name[] = L"Windows.ApplicationModel.Core.CoreApplication";
    HSTRING_HEADER header;
    HSTRING ref = NULL, copy = NULL, id = NULL;
    ICoreApplication *app = NULL;
    if (RoInitialize(RO_INIT_MULTITHREADED) != S_OK) return 10;
    if (RoInitialize(RO_INIT_MULTITHREADED) != S_FALSE) return 11;
    RoUninitialize();
    if (WindowsCreateStringReference(class_name, ARRAYSIZE(class_name)-1, &header, &ref)) return 12;
    if (WindowsDuplicateString(ref, &copy)) return 13;
    WindowsDeleteString(ref);
    if (RoGetActivationFactory(copy, &IID_ICoreApplication, (void **)&app)) return 14;
    WindowsDeleteString(copy);
    if (app->lpVtbl->get_Id(app, &id)) return 15;
    UINT32 len;
    const WCHAR *raw = WindowsGetStringRawBuffer(id, &len);
    const WCHAR expected[] = L"ProbeApp";
    if (len != ARRAYSIZE(expected)-1 || WindowsGetStringLen(id) != len) return 16;
    for (UINT32 i=0; i<=len; i++) if (raw[i]!=expected[i]) return 17;
    OutputDebugStringW(raw);
    WindowsDeleteString(id);
    app->lpVtbl->Release(app);
    RoUninitialize();
    OutputDebugStringA("WinRT probe passed\n");
    return 0;
}
